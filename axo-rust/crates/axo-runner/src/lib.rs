//! Local code runner for Projects.
//!
//! The runner owns one thing at a time per project: a directory lock, a
//! throwaway copy under `<workspace>/.axo/runs/<run id>`, and (on desktop) a
//! native Python or Bun process started inside that copy. Browser runtimes
//! (Pyodide, QuickJS, WebContainers) use the same lock, snapshot, and
//! finalize path so the real project files are never touched until the person
//! saves the result.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use axo_workspace::Workspace;
use serde::{Deserialize, Serialize};

/// A run that does not finish in this window is stopped.
pub const DEFAULT_TIMEOUT_SECS: u64 = 30;
/// stdout and stderr are each capped at this many bytes.
pub const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
/// A lock left behind by a crashed app stops blocking after this long.
pub const LOCK_STALE_SECS: u64 = 15 * 60;
/// Total copied size of one project snapshot.
const MAX_SNAPSHOT_BYTES: u64 = 64 * 1024 * 1024;
/// Largest text file sent to the browser runtimes.
const MAX_TEXT_FILE_BYTES: usize = 512 * 1024;
/// Total text sent to the browser runtimes.
const MAX_SNAPSHOT_TEXT_BYTES: usize = 4 * 1024 * 1024;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize)]
pub struct RunFile {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    pub run_id: String,
    pub project: String,
    pub files: Vec<RunFile>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct IncomingFile {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChangedFile {
    pub path: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobView {
    pub run_id: String,
    pub status: String,
    pub engine: String,
    pub entry: String,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    pub duration_ms: u64,
    pub changed: Vec<ChangedFile>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FinalizeResult {
    pub status: String,
    pub saved: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RuntimeInfo {
    pub platform: String,
    pub native: bool,
    pub python: bool,
    pub bun: bool,
    pub webcontainer: bool,
    pub timeout_secs: u64,
}

struct Job {
    id: String,
    engine: String,
    entry: String,
    status: String,
    exit_code: Option<i32>,
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    stdout: Arc<Mutex<Vec<u8>>>,
    stderr: Arc<Mutex<Vec<u8>>>,
    truncated: Arc<AtomicBool>,
    started: Instant,
    duration_ms: u64,
    changed: Vec<ChangedFile>,
}

struct RunEntry {
    project: String,
    dir: PathBuf,
    lock: PathBuf,
    job: Option<Arc<Mutex<Job>>>,
}

pub struct Runner {
    workspace: Workspace,
    runs_dir: PathBuf,
    locks_dir: PathBuf,
    runs: Mutex<HashMap<String, RunEntry>>,
}

impl Runner {
    pub fn new(workspace: Workspace) -> Result<Self> {
        let base = workspace.root().join(".axo");
        let runs_dir = base.join("runs");
        let locks_dir = base.join("locks");
        fs::create_dir_all(&runs_dir)?;
        fs::create_dir_all(&locks_dir)?;
        Ok(Self {
            workspace,
            runs_dir,
            locks_dir,
            runs: Mutex::new(HashMap::new()),
        })
    }

    /// What this build can run. Native process execution is limited to Windows
    /// so the browser/Android shells always use the WASM runtimes. Setting
    /// `AXO_RUN_NATIVE=1` lets a Linux development build use its own Python
    /// and Bun, which the Rust tests rely on.
    pub fn runtime_info(&self) -> RuntimeInfo {
        let platform = if cfg!(target_os = "android") {
            "android"
        } else if cfg!(windows) {
            "windows"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            "linux"
        };
        let native = cfg!(windows)
            || std::env::var("AXO_RUN_NATIVE").map(|v| v == "1").unwrap_or(false);
        let webcontainer = std::env::var("AXO_WEBCONTAINER_API_KEY")
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false);
        RuntimeInfo {
            platform: platform.to_string(),
            native,
            python: find_runtime(Runtime::Python).is_some(),
            bun: find_runtime(Runtime::Bun).is_some(),
            webcontainer,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
        }
    }

    /// Locks the project and copies it into a private run directory.
    pub fn prepare(&self, project: &str) -> Result<Snapshot> {
        validate_project(project)?;
        self.sweep();
        let project_dir = self.workspace.safe_path(project)?;
        if !project_dir.is_dir() {
            bail!("project `{project}` does not exist");
        }
        let run_id = new_run_id();
        let lock = self.acquire_lock(project, &run_id)?;
        let dir = self.runs_dir.join(&run_id);
        let result = (|| -> Result<Vec<RunFile>> {
            copy_snapshot(&project_dir, &dir)?;
            collect_text_files(&dir)
        })();
        let files = match result {
            Ok(files) => files,
            Err(error) => {
                let _ = fs::remove_dir_all(&dir);
                let _ = fs::remove_file(&lock);
                return Err(error);
            }
        };
        let mut runs = self.runs.lock().unwrap();
        runs.insert(
            run_id.clone(),
            RunEntry {
                project: project.to_string(),
                dir,
                lock,
                job: None,
            },
        );
        Ok(Snapshot {
            run_id,
            project: project.to_string(),
            files,
        })
    }

    /// Starts a native Python or Bun process inside the run copy.
    pub fn start_native(
        self: &Arc<Self>,
        run_id: &str,
        entry: &str,
        timeout_secs: Option<u64>,
    ) -> Result<JobView> {
        let (dir, project) = {
            let runs = self.runs.lock().unwrap();
            let entry = runs
                .get(run_id)
                .ok_or_else(|| anyhow::anyhow!("run `{run_id}` is not prepared"))?;
            (entry.dir.clone(), entry.project.clone())
        };
        let resolved = resolve_entry(&dir, entry)?;
        let runtime = match resolved.extension().and_then(|ext| ext.to_str()).map(|ext| ext.to_ascii_lowercase()).as_deref() {
            Some("py") => Runtime::Python,
            Some("js") | Some("mjs") | Some("cjs") => Runtime::Bun,
            _ => bail!("only Python and JavaScript files can run"),
        };
        let binary = find_runtime(runtime)
            .ok_or_else(|| anyhow::anyhow!("{} runtime is not available in this build", runtime.label()))?;
        let entry_name = resolved
            .strip_prefix(&dir)
            .unwrap_or(&resolved)
            .to_string_lossy()
            .replace('\\', "/");

        let mut command = Command::new(&binary);
        match runtime {
            Runtime::Python => {
                // `-s` skips user site-packages and `-X utf8` keeps local
                // modules importable from the run copy with UTF-8 output.
                command.arg("-s").arg("-B").arg("-X").arg("utf8").arg(&resolved);
            }
            Runtime::Bun => {
                command.arg("run").arg(&resolved);
            }
        }
        command
            .current_dir(&dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &dir)
            .env("USERPROFILE", &dir)
            .env("TMPDIR", dir.join(".tmp"))
            .env("TMP", dir.join(".tmp"))
            .env("TEMP", dir.join(".tmp"))
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("PYTHONUTF8", "1")
            .env("NO_COLOR", "1");
        let _ = fs::create_dir_all(dir.join(".tmp"));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW: no console flash behind the app window.
            command.creation_flags(0x0800_0000);
        }
        let mut child = command
            .spawn()
            .with_context(|| format!("starting {}", binary.display()))?;

        let stdout = Arc::new(Mutex::new(Vec::new()));
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let truncated = Arc::new(AtomicBool::new(false));
        let stdout_reader = child
            .stdout
            .take()
            .map(|pipe| spawn_reader(pipe, stdout.clone(), truncated.clone()));
        let stderr_reader = child
            .stderr
            .take()
            .map(|pipe| spawn_reader(pipe, stderr.clone(), truncated.clone()));

        let stop = Arc::new(AtomicBool::new(false));
        let timed_out = Arc::new(AtomicBool::new(false));
        let child = Arc::new(Mutex::new(Some(child)));
        let job = Arc::new(Mutex::new(Job {
            id: run_id.to_string(),
            engine: runtime.label().to_string(),
            entry: entry_name,
            status: "running".to_string(),
            exit_code: None,
            stop: stop.clone(),
            child: child.clone(),
            stdout: stdout.clone(),
            stderr: stderr.clone(),
            truncated: truncated.clone(),
            started: Instant::now(),
            duration_ms: 0,
            changed: Vec::new(),
        }));
        {
            let mut runs = self.runs.lock().unwrap();
            let run = runs
                .get_mut(run_id)
                .ok_or_else(|| anyhow::anyhow!("run `{run_id}` is not prepared"))?;
            if run.job.is_some() {
                bail!("run `{run_id}` was already started");
            }
            run.job = Some(job.clone());
        }

        let timeout = Duration::from_secs(timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS));
        let project_dir = self.workspace.safe_path(&project)?;
        let job_for_thread = job.clone();
        thread::Builder::new()
            .name("axo-runner".into())
            .spawn(move || {
                let deadline = Instant::now() + timeout;
                let mut exit = None;
                loop {
                    let mut guard = child.lock().unwrap();
                    if let Some(process) = guard.as_mut() {
                        match process.try_wait() {
                            Ok(Some(status)) => {
                                exit = Some(status);
                                *guard = None;
                                break;
                            }
                            Ok(None) => {}
                            Err(_) => {
                                *guard = None;
                                break;
                            }
                        }
                    } else {
                        break;
                    }
                    if stop.load(Ordering::SeqCst) {
                        if let Some(process) = guard.as_mut() {
                            let _ = process.kill();
                        }
                    }
                    if Instant::now() >= deadline {
                        timed_out.store(true, Ordering::SeqCst);
                        if let Some(process) = guard.as_mut() {
                            let _ = process.kill();
                        }
                    }
                    drop(guard);
                    thread::sleep(Duration::from_millis(25));
                }
                if let Some(handle) = stdout_reader {
                    let _ = handle.join();
                }
                if let Some(handle) = stderr_reader {
                    let _ = handle.join();
                }
                let changed = diff_dirs(&dir, &project_dir).unwrap_or_default();
                let mut job = job_for_thread.lock().unwrap();
                job.duration_ms = job.started.elapsed().as_millis() as u64;
                job.exit_code = exit.and_then(|status| status.code());
                job.status = if stop.load(Ordering::SeqCst) {
                    "stopped"
                } else if timed_out.load(Ordering::SeqCst) {
                    "timeout"
                } else if exit.map(|status| status.success()).unwrap_or(false) {
                    "done"
                } else {
                    "failed"
                }
                .to_string();
                job.changed = changed;
            })
            .context("starting the run watchdog")?;

        Ok(view_of(&job))
    }

    pub fn job(&self, run_id: &str) -> Result<JobView> {
        let job = self.job_handle(run_id)?;
        Ok(view_of(&job))
    }

    /// Asks the running process to stop. The watchdog marks it `stopped`.
    pub fn stop(&self, run_id: &str) -> Result<JobView> {
        let job = self.job_handle(run_id)?;
        {
            let guard = job.lock().unwrap();
            guard.stop.store(true, Ordering::SeqCst);
            let mut child = guard.child.lock().unwrap();
            if let Some(child) = child.as_mut() {
                let _ = child.kill();
            }
        }
        Ok(view_of(&job))
    }

    /// Writes the run's changed files back to the project (`save`) or drops
    /// the copy (`discard`), then releases the directory lock.
    pub fn finalize(
        &self,
        run_id: &str,
        action: &str,
        incoming: Option<Vec<IncomingFile>>,
    ) -> Result<FinalizeResult> {
        let entry = {
            let mut runs = self.runs.lock().unwrap();
            runs.remove(run_id)
                .ok_or_else(|| anyhow::anyhow!("run `{run_id}` is not prepared"))?
        };
        if let Some(job) = &entry.job {
            let running = job.lock().unwrap().status == "running";
            if running {
                if action == "save" {
                    // Put the entry back so the person can stop it or wait.
                    self.runs.lock().unwrap().insert(run_id.to_string(), entry);
                    bail!("the run is still active; stop it before saving");
                }
                let job_guard = job.lock().unwrap();
                job_guard.stop.store(true, Ordering::SeqCst);
                {
                    let mut child = job_guard.child.lock().unwrap();
                    if let Some(child) = child.as_mut() {
                        let _ = child.kill();
                    }
                }
            }
        }
        let project_dir = self.workspace.safe_path(&entry.project)?;
        let result = (|| -> Result<(String, Vec<String>)> {
            match action {
                "discard" => Ok(("discarded".to_string(), Vec::new())),
                "save" => {
                    if let Some(files) = incoming {
                        for file in files {
                            let relative = safe_relative(&file.path)?;
                            let target = entry.dir.join(&relative);
                            if let Some(parent) = target.parent() {
                                fs::create_dir_all(parent)?;
                            }
                            fs::write(&target, file.content.as_bytes())?;
                        }
                    }
                    let changed = diff_dirs(&entry.dir, &project_dir)?;
                    let mut saved = Vec::new();
                    for item in changed {
                        let target = self
                            .workspace
                            .safe_path(&format!("{}/{}", entry.project, item.path))?;
                        if item.status == "deleted" {
                            if target.is_file() {
                                fs::remove_file(&target)?;
                            }
                            continue;
                        }
                        if let Some(parent) = target.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        let source = entry.dir.join(&item.path);
                        if source.exists() {
                            fs::copy(&source, &target)?;
                            saved.push(item.path);
                        }
                    }
                    Ok(("saved".to_string(), saved))
                }
                _ => bail!("action must be `save` or `discard`"),
            }
        })();
        let _ = fs::remove_dir_all(&entry.dir);
        let _ = fs::remove_file(&entry.lock);
        let (status, saved) = result?;
        Ok(FinalizeResult { status, saved })
    }

    fn job_handle(&self, run_id: &str) -> Result<Arc<Mutex<Job>>> {
        let runs = self.runs.lock().unwrap();
        let entry = runs
            .get(run_id)
            .ok_or_else(|| anyhow::anyhow!("run `{run_id}` is not prepared"))?;
        entry
            .job
            .clone()
            .ok_or_else(|| anyhow::anyhow!("run `{run_id}` has not started"))
    }

    fn acquire_lock(&self, project: &str, run_id: &str) -> Result<PathBuf> {
        fs::create_dir_all(&self.locks_dir)?;
        let path = self.locks_dir.join(format!("{project}.lock"));
        for attempt in 0..2 {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut file) => {
                    let _ = writeln!(file, "{run_id}");
                    return Ok(path);
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    let stale = fs::metadata(&path)
                        .and_then(|meta| meta.modified())
                        .ok()
                        .and_then(|time| time.elapsed().ok())
                        .map(|age| age > Duration::from_secs(LOCK_STALE_SECS))
                        .unwrap_or(false);
                    if stale && attempt == 0 {
                        let _ = fs::remove_file(&path);
                        continue;
                    }
                    bail!("This project is already running in another window");
                }
                Err(error) => return Err(error.into()),
            }
        }
        bail!("could not lock project `{project}`")
    }

    /// Drops locks and run copies left behind by a crash or an older version.
    fn sweep(&self) {
        let stale = Duration::from_secs(LOCK_STALE_SECS);
        let runs = self.runs.lock().unwrap();
        if let Ok(entries) = fs::read_dir(&self.locks_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let old = entry
                    .metadata()
                    .ok()
                    .and_then(|meta| meta.modified().ok())
                    .and_then(|time| time.elapsed().ok())
                    .map(|age| age > stale)
                    .unwrap_or(false);
                if old && !runs.values().any(|run| run.lock == path) {
                    let _ = fs::remove_file(&path);
                }
            }
        }
        if let Ok(entries) = fs::read_dir(&self.runs_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if runs.contains_key(&name) {
                    continue;
                }
                let old = entry
                    .metadata()
                    .ok()
                    .and_then(|meta| meta.modified().ok())
                    .and_then(|time| time.elapsed().ok())
                    .map(|age| age > stale)
                    .unwrap_or(false);
                if old {
                    let _ = fs::remove_dir_all(&path);
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Runtime {
    Python,
    Bun,
}

impl Runtime {
    fn label(self) -> &'static str {
        match self {
            Runtime::Python => "python",
            Runtime::Bun => "bun",
        }
    }
}

fn new_run_id() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    format!(
        "run-{millis}-{}-{}",
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    )
}

fn validate_project(project: &str) -> Result<()> {
    if project.is_empty()
        || project == "."
        || project == ".."
        || project.starts_with('.')
        || project.contains('/')
        || project.contains('\\')
    {
        bail!("invalid project name");
    }
    Ok(())
}

/// A relative path inside the project that cannot escape it or touch hidden
/// folders. `__pycache__` is also refused so a run never writes bytecode back.
fn safe_relative(path: &str) -> Result<PathBuf> {
    let candidate = Path::new(path);
    if candidate.is_absolute() {
        bail!("absolute paths are not allowed");
    }
    let mut out = PathBuf::new();
    for component in candidate.components() {
        match component {
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                if name.starts_with('.') || name == "__pycache__" {
                    bail!("hidden paths are not allowed");
                }
                out.push(name.as_ref());
            }
            Component::CurDir => {}
            _ => bail!("path traversal is not allowed"),
        }
    }
    if out.as_os_str().is_empty() {
        bail!("empty path");
    }
    Ok(out)
}

fn resolve_entry(dir: &Path, entry: &str) -> Result<PathBuf> {
    if entry == "package.json" || entry.is_empty() {
        let package = dir.join("package.json");
        if !package.is_file() {
            bail!("package.json was not found in this project");
        }
        let text = fs::read_to_string(&package)?;
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
        if let Some(main) = parsed.get("main").and_then(|value| value.as_str()) {
            let relative = safe_relative(main)?;
            let target = dir.join(&relative);
            if target.is_file() {
                return Ok(target);
            }
        }
        for candidate in ["index.js", "main.js", "server.js"] {
            let target = dir.join(candidate);
            if target.is_file() {
                return Ok(target);
            }
        }
        bail!("package.json has no runnable entry; open a .js file and run it");
    }
    let relative = safe_relative(entry)?;
    let target = dir.join(relative);
    if !target.is_file() {
        bail!("`{entry}` was not found in the project");
    }
    Ok(target)
}

fn find_runtime(runtime: Runtime) -> Option<PathBuf> {
    let candidates: Vec<String> = match runtime {
        Runtime::Python => vec!["python.exe".into(), "python3".into(), "python".into()],
        Runtime::Bun => vec!["bun.exe".into(), "bun".into()],
    };
    let resource_names: &[&str] = match runtime {
        Runtime::Python => &["python/python.exe", "python/bin/python3", "python/python3"],
        Runtime::Bun => &["bun/bun.exe", "bun/bun"],
    };
    let env_key = match runtime {
        Runtime::Python => "AXO_PYTHON",
        Runtime::Bun => "AXO_BUN",
    };
    if let Ok(explicit) = std::env::var(env_key) {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Some(path);
        }
    }
    if let Ok(resources) = std::env::var("AXO_RUNNER_RESOURCES") {
        for name in resource_names {
            let path = Path::new(&resources).join(name);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for name in &candidates {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn copy_snapshot(source: &Path, target: &Path) -> Result<()> {
    fs::create_dir_all(target)?;
    let mut budget = MAX_SNAPSHOT_BYTES;
    copy_dir(source, target, &mut budget)
}

fn copy_dir(source: &Path, target: &Path, budget: &mut u64) -> Result<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "__pycache__" {
            continue;
        }
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let from = entry.path();
        let to = target.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir(&from, &to, budget)?;
        } else if file_type.is_file() {
            let size = entry.metadata()?.len();
            if size > *budget {
                bail!("project is larger than the 64 MB run limit");
            }
            *budget -= size;
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

fn is_text_path(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref(),
        Some("py")
            | Some("js")
            | Some("mjs")
            | Some("cjs")
            | Some("jsx")
            | Some("ts")
            | Some("tsx")
            | Some("json")
            | Some("txt")
            | Some("md")
            | Some("csv")
            | Some("html")
            | Some("htm")
            | Some("css")
            | Some("toml")
            | Some("yaml")
            | Some("yml")
            | Some("ini")
            | Some("cfg")
            | Some("sh")
            | Some("in")
            | Some("xml")
            | Some("svg")
    )
}

fn collect_text_files(dir: &Path) -> Result<Vec<RunFile>> {
    let mut paths = Vec::new();
    walk_files(dir, dir, &mut paths)?;
    paths.sort();
    let mut files = Vec::new();
    let mut total = 0usize;
    for relative in paths {
        if !is_text_path(&relative) {
            continue;
        }
        let path = dir.join(&relative);
        let bytes = fs::read(&path)?;
        if bytes.len() > MAX_TEXT_FILE_BYTES {
            continue;
        }
        let Ok(content) = String::from_utf8(bytes) else {
            continue;
        };
        if total + content.len() > MAX_SNAPSHOT_TEXT_BYTES {
            break;
        }
        total += content.len();
        files.push(RunFile {
            path: relative.to_string_lossy().replace('\\', "/"),
            content,
        });
    }
    Ok(files)
}

fn walk_files(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "__pycache__" {
            continue;
        }
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            walk_files(&path, base, out)?;
        } else if file_type.is_file() {
            if let Ok(relative) = path.strip_prefix(base) {
                out.push(relative.to_path_buf());
            }
        }
    }
    Ok(())
}

fn snapshot_map(dir: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut paths = Vec::new();
    walk_files(dir, dir, &mut paths)?;
    let mut out = BTreeMap::new();
    for relative in paths {
        let bytes = fs::read(dir.join(&relative))?;
        out.insert(relative.to_string_lossy().replace('\\', "/"), bytes);
    }
    Ok(out)
}

fn diff_dirs(run_dir: &Path, project_dir: &Path) -> Result<Vec<ChangedFile>> {
    let run = snapshot_map(run_dir)?;
    let project = snapshot_map(project_dir)?;
    let mut changed = Vec::new();
    for path in project.keys() {
        if !run.contains_key(path) {
            changed.push(ChangedFile {
                path: path.clone(),
                status: "deleted".to_string(),
            });
        }
    }
    for (path, bytes) in &run {
        match project.get(path) {
            None => changed.push(ChangedFile {
                path: path.clone(),
                status: "added".to_string(),
            }),
            Some(before) if before != bytes => changed.push(ChangedFile {
                path: path.clone(),
                status: "modified".to_string(),
            }),
            Some(_) => {}
        }
    }
    changed.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(changed)
}

fn spawn_reader<R: Read + Send + 'static>(
    mut pipe: R,
    buffer: Arc<Mutex<Vec<u8>>>,
    truncated: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => {
                    let mut guard = buffer.lock().unwrap();
                    let room = MAX_OUTPUT_BYTES.saturating_sub(guard.len());
                    if room == 0 {
                        truncated.store(true, Ordering::SeqCst);
                        continue;
                    }
                    let take = room.min(read);
                    guard.extend_from_slice(&chunk[..take]);
                    if take < read {
                        truncated.store(true, Ordering::SeqCst);
                    }
                }
                Err(_) => break,
            }
        }
    })
}

fn view_of(job: &Arc<Mutex<Job>>) -> JobView {
    let job = job.lock().unwrap();
    let output = |buffer: &Arc<Mutex<Vec<u8>>>| -> String {
        let bytes = buffer.lock().unwrap();
        String::from_utf8_lossy(&bytes).to_string()
    };
    JobView {
        run_id: job.id.clone(),
        status: job.status.clone(),
        engine: job.engine.clone(),
        entry: job.entry.clone(),
        exit_code: job.exit_code,
        stdout: output(&job.stdout),
        stderr: output(&job.stderr),
        truncated: job.truncated.load(Ordering::SeqCst),
        duration_ms: job.duration_ms,
        changed: job.changed.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(name: &str) -> (Arc<Runner>, PathBuf, String) {
        let base = std::env::temp_dir().join(format!(
            "axo-runner-{name}-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        let workspace_dir = base.join("workspace");
        let workspace = Workspace::at(&workspace_dir);
        let project = "demo".to_string();
        fs::create_dir_all(workspace_dir.join(&project)).unwrap();
        fs::write(
            workspace_dir.join(&project).join("main.py"),
            "total = 2 + 3\nprint('sum', total)\nwith open('out.txt', 'w') as f:\n    f.write('saved by python')\n",
        )
        .unwrap();
        fs::write(workspace_dir.join(&project).join("data.txt"), "hello").unwrap();
        (Arc::new(Runner::new(workspace).unwrap()), base, project)
    }

    fn wait_for(runner: &Runner, run_id: &str) -> JobView {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let view = runner.job(run_id).unwrap();
            if view.status != "running" {
                return view;
            }
            assert!(Instant::now() < deadline, "run did not finish");
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_second_run_waits_for_the_lock() {
        let (runner, base, project) = setup("lock");
        let first = runner.prepare(&project).unwrap();
        assert!(runner.prepare(&project).is_err());
        runner.finalize(&first.run_id, "discard", None).unwrap();
        let second = runner.prepare(&project).unwrap();
        runner.finalize(&second.run_id, "discard", None).unwrap();
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn a_snapshot_copies_project_text_and_hides_dotfiles() {
        let (runner, base, project) = setup("snapshot");
        fs::write(base.join("workspace").join(&project).join(".secret"), "nope").unwrap();
        let snapshot = runner.prepare(&project).unwrap();
        let paths: Vec<_> = snapshot.files.iter().map(|file| file.path.as_str()).collect();
        assert!(paths.contains(&"main.py"));
        assert!(paths.contains(&"data.txt"));
        assert!(!paths.iter().any(|path| path.starts_with('.')));
        runner.finalize(&snapshot.run_id, "discard", None).unwrap();
        let _ = fs::remove_dir_all(base);
    }

    #[cfg(unix)]
    #[test]
    fn native_python_runs_in_the_copy_and_saves_changes() {
        if find_runtime(Runtime::Python).is_none() {
            return;
        }
        let (runner, base, project) = setup("native");
        let snapshot = runner.prepare(&project).unwrap();
        let view = runner.start_native(&snapshot.run_id, "main.py", Some(10)).unwrap();
        assert_eq!(view.status, "running");
        let done = wait_for(&runner, &snapshot.run_id);
        assert_eq!(done.status, "done");
        assert_eq!(done.exit_code, Some(0));
        assert!(done.stdout.contains("sum 5"), "stdout was {:?}", done.stdout);
        assert_eq!(done.changed.len(), 1);
        assert_eq!(done.changed[0].path, "out.txt");
        assert_eq!(done.changed[0].status, "added");
        // Nothing reaches the real project before save.
        assert!(!base.join("workspace").join(&project).join("out.txt").exists());
        let saved = runner.finalize(&snapshot.run_id, "save", None).unwrap();
        assert_eq!(saved.status, "saved");
        assert_eq!(saved.saved, vec!["out.txt".to_string()]);
        let out = fs::read_to_string(base.join("workspace").join(&project).join("out.txt")).unwrap();
        assert_eq!(out, "saved by python");
        let _ = fs::remove_dir_all(base);
    }

    #[cfg(unix)]
    #[test]
    fn native_python_can_be_stopped_or_timed_out() {
        if find_runtime(Runtime::Python).is_none() {
            return;
        }
        let (runner, base, project) = setup("timeout");
        fs::write(
            base.join("workspace").join(&project).join("slow.py"),
            "import time\nprint('start', flush=True)\ntime.sleep(5)\n",
        )
        .unwrap();
        let snapshot = runner.prepare(&project).unwrap();
        runner.start_native(&snapshot.run_id, "slow.py", Some(1)).unwrap();
        let done = wait_for(&runner, &snapshot.run_id);
        assert_eq!(done.status, "timeout");
        runner.finalize(&snapshot.run_id, "discard", None).unwrap();

        let snapshot = runner.prepare(&project).unwrap();
        runner.start_native(&snapshot.run_id, "slow.py", Some(10)).unwrap();
        thread::sleep(Duration::from_millis(120));
        runner.stop(&snapshot.run_id).unwrap();
        let done = wait_for(&runner, &snapshot.run_id);
        assert_eq!(done.status, "stopped");
        runner.finalize(&snapshot.run_id, "discard", None).unwrap();
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn browser_files_are_written_into_the_copy_before_save() {
        let (runner, base, project) = setup("browser");
        let snapshot = runner.prepare(&project).unwrap();
        let changed = vec![IncomingFile {
            path: "out.txt".to_string(),
            content: "from pyodide".to_string(),
        }];
        let saved = runner.finalize(&snapshot.run_id, "save", Some(changed)).unwrap();
        assert_eq!(saved.saved, vec!["out.txt".to_string()]);
        let out = fs::read_to_string(base.join("workspace").join(&project).join("out.txt")).unwrap();
        assert_eq!(out, "from pyodide");
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn traversal_and_hidden_paths_are_refused() {
        assert!(safe_relative("../escape.py").is_err());
        assert!(safe_relative("/abs.py").is_err());
        assert!(safe_relative(".git/config").is_err());
        assert!(safe_relative("__pycache__/x.pyc").is_err());
        assert!(safe_relative("src/main.py").is_ok());
        assert!(validate_project("../demo").is_err());
        assert!(validate_project(".hidden").is_err());
    }
}

//! One workspace root, resolved once, so Axo never writes to two places.

use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{bail, Context, Result};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct FileEntry {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub kind: &'static str,
    pub modified: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Project {
    pub name: String,
    pub files: Vec<FileEntry>,
    pub updated: u64,
}

#[derive(Debug, Clone)]
pub struct Workspace {
    root: PathBuf,
}

const MAX_ZIP_BYTES: u64 = 64 * 1024 * 1024;

impl Workspace {
    /// `AXO_WORKSPACE` wins, then `<repo>/workspace`.
    pub fn resolve() -> Self {
        let root = match std::env::var("AXO_WORKSPACE") {
            Ok(value) if !value.trim().is_empty() => PathBuf::from(value),
            _ => PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../..")
                .join("workspace"),
        };
        Self::at(root)
    }

    /// Creates the folder when missing and stores its canonical path, so the UI
    /// never shows `..` segments.
    pub fn at(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let _ = fs::create_dir_all(&root);
        let root = root.canonicalize().unwrap_or(root);
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn ensure(&self) -> Result<()> {
        fs::create_dir_all(&self.root)
            .with_context(|| format!("creating workspace at {}", self.root.display()))
    }

    /// Joins a relative path and refuses anything that could escape the root.
    pub fn safe_path(&self, relative: &str) -> Result<PathBuf> {
        let candidate = Path::new(relative);
        if candidate.is_absolute() {
            bail!("absolute paths are not allowed");
        }
        for component in candidate.components() {
            match component {
                Component::Normal(_) => {}
                Component::CurDir => {}
                _ => bail!("path traversal is not allowed"),
            }
        }
        let joined = self.root.join(candidate);
        if !joined.starts_with(&self.root) {
            bail!("path escapes the workspace");
        }
        Ok(joined)
    }

    fn is_hidden_relative(relative: &Path) -> bool {
        relative.components().any(|component| match component {
            Component::Normal(name) => name.to_string_lossy().starts_with('.'),
            _ => false,
        })
    }

    pub fn projects(&self) -> Result<Vec<Project>> {
        self.ensure()?;
        let mut projects = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if !file_type.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            projects.push(self.project(&name)?);
        }
        projects.sort_by(|a, b| b.updated.cmp(&a.updated));
        Ok(projects)
    }

    /// Files Axo writes without a folder, such as a one-off report.
    pub fn root_files(&self) -> Result<Vec<FileEntry>> {
        self.ensure()?;
        let mut files = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let metadata = entry.metadata()?;
            if metadata.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis() as u64)
                .unwrap_or(0);
            files.push(FileEntry {
                path: name.clone(),
                name,
                size: metadata.len(),
                kind: kind_of(&entry.path()),
                modified,
            });
        }
        files.sort_by(|a, b| b.modified.cmp(&a.modified));
        Ok(files)
    }

    pub fn project(&self, name: &str) -> Result<Project> {
        let dir = self.safe_path(name)?;
        if !dir.is_dir() {
            bail!("project `{name}` does not exist");
        }
        let mut files = Vec::new();
        let mut updated = 0;
        walk(&dir, &self.root, &mut files, &mut updated)?;
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Project {
            name: name.to_string(),
            files,
            updated,
        })
    }

    pub fn read_text(&self, relative: &str) -> Result<String> {
        let path = self.safe_path(relative)?;
        let bytes = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        if bytes.len() > 2 * 1024 * 1024 {
            bail!("file is larger than 2 MB");
        }
        Ok(String::from_utf8_lossy(&bytes).to_string())
    }

    pub fn write(&self, relative: &str, content: &str) -> Result<PathBuf> {
        let path = self.safe_path(relative)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, content).with_context(|| format!("writing {}", path.display()))?;
        Ok(path)
    }

    pub fn write_bytes(&self, relative: &str, bytes: &[u8]) -> Result<PathBuf> {
        let path = self.safe_path(relative)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, bytes).with_context(|| format!("writing {}", path.display()))?;
        Ok(path)
    }

    pub fn zip_project(&self, name: &str) -> Result<Vec<u8>> {
        let project = self.project(name)?;
        let mut buffer = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buffer);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            let mut total = 0u64;
            for file in project.files {
                let path = self.safe_path(&file.path)?;
                total += file.size;
                if total > MAX_ZIP_BYTES {
                    bail!("project is larger than 64 MB");
                }
                writer.start_file(file.path.clone(), options)?;
                let bytes = fs::read(&path)?;
                writer.write_all(&bytes)?;
            }
            writer.finish()?;
        }
        Ok(buffer.into_inner())
    }
}

fn walk(dir: &Path, root: &Path, files: &mut Vec<FileEntry>, updated: &mut u64) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let relative = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        if Workspace::is_hidden_relative(&relative) {
            continue;
        }
        let metadata = entry.metadata()?;
        if metadata.is_dir() {
            walk(&path, root, files, updated)?;
            continue;
        }
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        *updated = (*updated).max(modified);
        files.push(FileEntry {
            path: relative.to_string_lossy().replace('\\', "/"),
            name: entry.file_name().to_string_lossy().to_string(),
            size: metadata.len(),
            kind: kind_of(&path),
            modified,
        });
    }
    Ok(())
}

fn kind_of(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.to_ascii_lowercase())
        .as_deref()
    {
        Some("md") | Some("markdown") => "markdown",
        Some("html") | Some("htm") => "html",
        Some("csv") | Some("xlsx") | Some("xls") | Some("numbers") => "sheet",
        Some("pptx") | Some("key") => "slides",
        Some("pdf") | Some("docx") | Some("doc") | Some("txt") | Some("rtf") => "document",
        Some("png") | Some("jpg") | Some("jpeg") | Some("gif") | Some("webp") | Some("svg") => {
            "image"
        }
        Some("rs") | Some("ts") | Some("tsx") | Some("js") | Some("jsx") | Some("py")
        | Some("go") | Some("java") | Some("kt") | Some("swift") | Some("c") | Some("h")
        | Some("cpp") | Some("cs") | Some("rb") | Some("php") | Some("sh") | Some("json")
        | Some("toml") | Some("yaml") | Some("yml") | Some("css") | Some("sql") => "code",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_workspace(label: &str) -> Workspace {
        let root = std::env::temp_dir().join(format!("axo-ws-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Workspace::at(root)
    }

    #[test]
    fn rejects_path_escapes() {
        let workspace = temp_workspace("escape");
        assert!(workspace.safe_path("../secrets").is_err());
        assert!(workspace.safe_path("/etc/passwd").is_err());
        assert!(workspace.safe_path("project/notes.md").is_ok());
    }

    #[test]
    fn hides_dot_folders_and_classifies_files() {
        let workspace = temp_workspace("projects");
        workspace.write("demo/index.html", "<h1>hi</h1>").unwrap();
        workspace.write("demo/notes.md", "# Notes").unwrap();
        workspace.write(".browser-profile/cookie", "x").unwrap();

        let projects = workspace.projects().unwrap();
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].name, "demo");
        assert_eq!(projects[0].files.len(), 2);
        assert!(projects[0]
            .files
            .iter()
            .any(|file| file.path == "demo/index.html"));

        let kinds: Vec<&str> = projects[0].files.iter().map(|file| file.kind).collect();
        assert!(kinds.contains(&"html"));
        assert!(kinds.contains(&"markdown"));
        let _ = fs::remove_dir_all(workspace.root());
    }

    #[test]
    fn zips_a_project() {
        let workspace = temp_workspace("zip");
        workspace.write("deck/slide.md", "# Slide").unwrap();
        let project = workspace.project("deck").unwrap();
        assert_eq!(project.files[0].path, "deck/slide.md");
        let bytes = workspace.zip_project("deck").unwrap();
        assert!(bytes.len() > 20);
        let _ = fs::remove_dir_all(workspace.root());
    }
}

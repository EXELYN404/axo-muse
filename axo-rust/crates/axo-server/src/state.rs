use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64};
use std::sync::Arc;

use axo_agent::Engine;
use axo_billing::Billing;
use axo_memory::Memory;
use axo_browser::BrowserManager;
use axo_runner::Runner;
use axo_skill_loader::Registry;
use axo_updater::Updater;
use axo_verifier::DEFAULT_HEIGHT;
use axo_workspace::Workspace;

#[derive(Clone)]
pub struct AppState {
    pub engine: Arc<Engine>,
    pub skills: Arc<Registry>,
    pub workspace: Workspace,
    pub runner: Arc<Runner>,
    pub browser: Arc<BrowserManager>,
    pub billing: Arc<Billing>,
    pub memory: Arc<Memory>,
    pub updater: Arc<Updater>,
    pub data_dir: PathBuf,
    pub ingest_running: Arc<AtomicBool>,
    pub ingest_entries: Arc<AtomicI64>,
    pub started: std::time::Instant,
}

impl AppState {
    pub fn new(data_dir: PathBuf, workspace: Workspace) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&data_dir)?;
        workspace.ensure()?;
        let runner = Arc::new(Runner::new(workspace.clone())?);
        let db = Arc::new(axo_agent::db::Db::open(&data_dir.join("axo.db"))?);
        let skills = Arc::new(Registry::open(&data_dir.join("registry").join("registry.db"))?);
        let entries = skills.count();
        let billing = Arc::new(Billing::open(&data_dir.join("subscription.db"))?);
        let memory = Arc::new(Memory::open(&data_dir.join("memory.db"))?);
        let updater = Arc::new(Updater::new(workspace.root().join(".updates")));
        let browser = Arc::new(BrowserManager::with_search(
            &data_dir,
            workspace.root().join(".browser-profile"),
            &[],
        ));
        Ok(Self {
            engine: Arc::new(Engine::new(db)),
            skills,
            workspace,
            runner,
            browser,
            billing,
            memory,
            updater,
            data_dir,
            ingest_running: Arc::new(AtomicBool::new(false)),
            ingest_entries: Arc::new(AtomicI64::new(entries)),
            started: std::time::Instant::now(),
        })
    }

    pub fn screenshot_width(&self) -> u32 {
        axo_verifier::DEFAULT_WIDTH
    }

    pub fn screenshot_height(&self) -> u32 {
        DEFAULT_HEIGHT
    }

    pub fn preview_dir(&self) -> PathBuf {
        self.data_dir.join("previews")
    }

    pub fn fetched_dir(&self) -> PathBuf {
        self.data_dir.join("fetched")
    }
}

//! Shared runtime. Everything an agent, a tool, or a command needs.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;

use crate::catalog::Catalog;
use crate::config::{load_shop_config, Paths, ShopConfig};
use crate::jev::JevClient;
use crate::secrets::Secrets;

pub struct AppCtx {
    pub cfg: ShopConfig,
    pub paths: Paths,
    pub catalog: Catalog,
    pub secrets: Secrets,
    /// Web requests. Bounded by the web timeout.
    pub http: reqwest::Client,
    /// Model streams. No total timeout, a stream may pause while a model thinks.
    pub llm: reqwest::Client,
    pub jev: JevClient,
    pub cwd: PathBuf,
    /// The project root, symlinks resolved. Every path guard compares against it.
    pub root: PathBuf,
    pub policy: std::sync::Arc<crate::policy::Rules>,
    pub staff: crate::staff::Staff,
    /// Logs one line per model call. The rolling windows are computed from it.
    pub ledger: crate::budget::UsageLedger,
    /// The library agents read from. Private books stay out unless opened.
    pub shelf: crate::bookshelf::Shelf,
    /// Fetch and search that never hang.
    pub web: crate::web::Web,
    /// The router's priors and floors.
    pub router: crate::router::Rules,
    /// One line per finished unit. History outranks a prior once there is enough of it.
    pub results: crate::budget::ResultsLedger,
    /// What the boss may change while the Shop is open.
    pub tune: std::sync::RwLock<crate::config::Tune>,
    /// Keys swapped in while the Shop is open. They stand over the file and the shell.
    pub keys: std::sync::RwLock<std::collections::HashMap<String, String>>,
}

impl AppCtx {
    pub fn load(cwd: PathBuf) -> Result<AppCtx> {
        let paths = Paths::detect();
        let cfg = load_shop_config(&paths)?;
        let catalog = Catalog::load(&paths)?;
        let secrets = Secrets::load();
        std::fs::create_dir_all(paths.log_dir()).ok();

        let http = reqwest::Client::builder()
            .user_agent(&cfg.web.user_agent)
            .timeout(Duration::from_secs(cfg.web.timeout_secs))
            .build()?;
        let llm = reqwest::Client::builder()
            .user_agent(&cfg.web.user_agent)
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(600))
            .build()?;
        let jev_key = secrets.get(&cfg.jev.key_env);
        let jev_http = reqwest::Client::builder()
            .user_agent(&cfg.web.user_agent)
            .build()?;
        let jev = JevClient::new(jev_http, &cfg.jev, jev_key, secrets.clone());

        let root = cwd.canonicalize().unwrap_or_else(|_| cwd.clone());
        let policy = std::sync::Arc::new(crate::policy::Rules::load(&paths)?);
        let shelf = crate::bookshelf::Shelf::load(cfg.bookshelf_dir(), false);
        let staff = crate::staff::Staff::load(&cfg.bookshelf_dir(), &cfg.staff.books)?;
        let ledger = crate::budget::UsageLedger::open(&paths)?;
        let web = crate::web::Web::new(&cfg.web, &secrets, paths.cache_dir.join("web"))?;
        let router = crate::router::Rules::load(&paths)?;
        let results = crate::budget::ResultsLedger::open(&paths)?;
        let tune = std::sync::RwLock::new(cfg.tune());
        let keys = std::sync::RwLock::new(std::collections::HashMap::new());

        Ok(AppCtx { cfg, paths, catalog, secrets, http, llm, jev, cwd, root, policy, staff, ledger, shelf, web, router, results, tune, keys })
    }

    /// The key for a provider, or None when the provider needs none.
    /// The settings as they stand right now.
    pub fn tune(&self) -> crate::config::Tune {
        self.tune.read().map(|t| *t).unwrap_or_else(|_| self.cfg.tune())
    }

    pub fn retune(&self, change: impl FnOnce(&mut crate::config::Tune)) {
        if let Ok(mut tune) = self.tune.write() {
            change(&mut tune);
        }
    }

    pub fn key_for(&self, provider: &crate::catalog::Provider) -> Option<crate::secrets::Secret> {
        if let Some(value) = self.keys.read().ok().and_then(|keys| keys.get(&provider.api_key_env).cloned()) {
            return (!value.is_empty()).then(|| crate::secrets::Secret::new(value));
        }
        self.secrets.get(&provider.api_key_env)
    }

    /// Hold a swapped key for the rest of this process.
    pub fn swap_key(&self, name: &str, value: &str) {
        if let Ok(mut keys) = self.keys.write() {
            keys.insert(name.to_string(), value.to_string());
        }
    }

    pub fn redact(&self, text: &str) -> String {
        self.secrets.redact(text)
    }
}

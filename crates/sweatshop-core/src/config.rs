//! `shop.toml`. Defaults are the embedded file, so the TOML is the single
//! source. A user file at `~/.config/sweatshop/shop.toml` is deep merged on top.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

pub const DEFAULT_SHOP: &str = include_str!("../../../config/shop.toml");

#[derive(Clone, Debug, Deserialize)]
pub struct ShopConfig {
    pub shop: ShopSection,
    pub staff: StaffSection,
    pub agent: AgentSection,
    pub shell: ShellSection,
    pub web: WebSection,
    pub jev: JevSection,
    pub theme: ThemeSection,
    pub cheatsheet: CheatsheetSection,
    pub shift: ShiftSection,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Autonomy {
    /// Every work order asks.
    Micromanage,
    /// Approved work runs hands off. Outside it asks.
    Delegate,
    /// Only one-way doors ask.
    Autopilot,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ShopSection {
    /// Empty means `~/dev/bookshelf`.
    pub bookshelf: String,
    pub autonomy: Autonomy,
    /// Work orders estimated under this many credits run without approval. 0 = always ask.
    pub auto_approve_credits: f64,
    pub max_parallel: usize,
    pub failover: bool,
    pub reduce_motion: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct StaffSection {
    /// Shelf-relative roster books. Empty means contractors only.
    pub books: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct AgentSection {
    pub max_turns: u32,
    pub overrun_ratio: f64,
    pub max_output_tokens: u64,
    pub stall_secs: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ShellSection {
    /// Empty means `$SHELL`.
    pub program: String,
    pub login: bool,
    pub timeout_secs: u64,
    pub max_timeout_secs: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct WebSection {
    pub timeout_secs: u64,
    pub user_agent: String,
    pub proxies: Vec<String>,
    pub brave_key_env: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct JevSection {
    pub enabled: bool,
    pub url: String,
    pub model: String,
    pub key_env: String,
    pub timeout_ms: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ThemeSection {
    pub desk: String,
    pub watch: String,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CheatsheetMode {
    Window,
    Popup,
    Off,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CheatsheetSection {
    pub mode: CheatsheetMode,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ShiftSection {
    pub autorestore: bool,
}

/// What the boss may change while the Shop is open. One copy, and everything
/// reads it live, so a change takes effect on the next run and not the next launch.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct Tune {
    /// Work orders estimated under this many credits run without approval. 0 = always ask.
    pub auto_approve_credits: f64,
    /// Contractors running at once.
    pub max_parallel: usize,
    /// Move work to another provider when a window empties.
    pub failover: bool,
    /// Every fade becomes a plain step.
    pub reduce_motion: bool,
    pub autonomy: Autonomy,
    pub cheatsheet: CheatsheetMode,
}

impl ShopConfig {
    pub fn tune(&self) -> Tune {
        Tune {
            auto_approve_credits: self.shop.auto_approve_credits,
            max_parallel: self.shop.max_parallel,
            failover: self.shop.failover,
            reduce_motion: self.shop.reduce_motion,
            autonomy: self.shop.autonomy,
            cheatsheet: self.cheatsheet.mode,
        }
    }

    pub fn bookshelf_dir(&self) -> PathBuf {
        if self.shop.bookshelf.is_empty() {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("dev")
                .join("bookshelf")
        } else {
            expand_tilde(&self.shop.bookshelf)
        }
    }

    pub fn shell_program(&self) -> String {
        if !self.shell.program.is_empty() {
            return expand_tilde(&self.shell.program).to_string_lossy().into_owned();
        }
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())
    }
}

pub fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(path)
}

/// XDG locations. Every path the app writes lives under one of these.
#[derive(Clone, Debug)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub state_dir: PathBuf,
}

impl Paths {
    pub fn detect() -> Self {
        let base = |f: fn() -> Option<PathBuf>, fallback: &str| f().unwrap_or_else(|| PathBuf::from(fallback));
        Paths {
            config_dir: base(dirs::config_dir, "~/.config").join("sweatshop"),
            data_dir: base(dirs::data_dir, "~/.local/share").join("sweatshop"),
            cache_dir: base(dirs::cache_dir, "~/.cache").join("sweatshop"),
            state_dir: base(dirs::state_dir, "~/.local/state").join("sweatshop"),
        }
    }

    pub fn shifts_dir(&self) -> PathBuf {
        self.data_dir.join("shifts")
    }

    pub fn log_dir(&self) -> PathBuf {
        self.state_dir.join("log")
    }

    pub fn usage_log(&self) -> PathBuf {
        self.data_dir.join("usage.jsonl")
    }

    pub fn ledger_log(&self) -> PathBuf {
        self.data_dir.join("ledger.jsonl")
    }
}

/// Load a TOML config. The embedded default is the base, a user file is merged
/// on top, so a user only needs to list what they change.
pub fn load_toml<T: serde::de::DeserializeOwned>(default: &str, user_file: &Path) -> Result<T> {
    let mut value: toml::Value = toml::from_str(default).context("parsing the embedded default")?;
    if user_file.exists() {
        let text = std::fs::read_to_string(user_file)
            .with_context(|| format!("reading {}", user_file.display()))?;
        let over: toml::Value = text.parse().with_context(|| format!("parsing {}", user_file.display()))?;
        merge(&mut value, &over);
    }
    value
        .try_into()
        .map_err(|e: toml::de::Error| anyhow::anyhow!("invalid config, {e}. Check {} and config/shop.toml", user_file.display()))
}

/// Deep merge tables. Arrays and scalars are replaced whole.
pub fn merge(base: &mut toml::Value, over: &toml::Value) {
    match (&mut *base, over) {
        (toml::Value::Table(b), toml::Value::Table(o)) => {
            for (k, v) in o {
                match b.get_mut(k) {
                    Some(slot) if slot.is_table() && v.is_table() => merge(slot, v),
                    _ => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (slot, _) => *slot = over.clone(),
    }
}

pub fn load_shop_config(paths: &Paths) -> Result<ShopConfig> {
    load_toml(DEFAULT_SHOP, &paths.config_dir.join("shop.toml"))
}

/// Every setting the popup can change. Its key, the text of its value, and
/// what it does. One row per setting, in the order the popup shows them.
pub fn tunables(tune: &Tune) -> Vec<(&'static str, String, &'static str)> {
    let word = |on: bool| if on { "true".to_string() } else { "false".to_string() };
    vec![
        ("shop.auto_approve_credits", format!("{}", tune.auto_approve_credits), "work orders estimated under this many credits run without asking. 0 always asks"),
        ("shop.max_parallel", tune.max_parallel.to_string(), "contractors running at once"),
        ("shop.failover", word(tune.failover), "move work to another provider when a window empties"),
        ("shop.reduce_motion", word(tune.reduce_motion), "every fade becomes a plain step"),
        ("shop.autonomy", format!("{:?}", tune.autonomy).to_lowercase(), "micromanage asks for every order. delegate runs approved work. autopilot asks only at one-way doors"),
        ("cheatsheet.mode", format!("{:?}", tune.cheatsheet).to_lowercase(), "the hotkeys open in a window, a popup, or not at all"),
    ]
}

/// Write one setting into the boss's own `shop.toml`. The embedded default is
/// never touched, and the rest of his file keeps its words and its comments.
/// False when the setting is not one the Shop knows.
pub fn set_user(paths: &Paths, key: &str, text: &str) -> Result<bool> {
    let Some((table, field)) = key.split_once('.') else { return Ok(false) };
    let known = match table {
        "shop" => ["auto_approve_credits", "max_parallel", "failover", "reduce_motion", "autonomy"],
        "cheatsheet" => ["mode", "", "", "", ""],
        _ => return Ok(false),
    };
    if !known.contains(&field) {
        return Ok(false);
    }
    let path = paths.config_dir.join("shop.toml");
    std::fs::create_dir_all(&paths.config_dir).with_context(|| format!("creating {}", paths.config_dir.display()))?;
    let mut doc: toml_edit::DocumentMut = match std::fs::read_to_string(&path) {
        Ok(text) => text.parse().map_err(|e: toml_edit::TomlError| anyhow::anyhow!("{} is not valid TOML, {e}", path.display()))?,
        Err(_) => toml_edit::DocumentMut::new(),
    };
    let root = doc.as_table_mut();
    if root.get(table).is_none_or(|item| item.is_none()) {
        let mut fresh = toml_edit::Table::new();
        fresh.set_implicit(true);
        root.insert(table, toml_edit::Item::Table(fresh));
    }
    let section = root.get_mut(table).and_then(|item| item.as_table_mut()).context("a section that is not a table")?;
    let mut value: toml_edit::Value = text.trim().parse().map_err(|e: toml_edit::TomlError| anyhow::anyhow!("{text:?} is not a value a setting takes. {e}"))?;
    if let Some(toml_edit::Item::Value(old)) = section.get(field) {
        value.decor_mut().clone_from(old.decor());
    }
    section[field] = toml_edit::Item::Value(value);
    std::fs::write(&path, doc.to_string()).with_context(|| format!("writing {}", path.display()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_file_overrides_only_what_it_lists() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("shop.toml"), "[shop]\nmax_parallel = 9\n").unwrap();
        let cfg: ShopConfig = load_toml(DEFAULT_SHOP, &dir.path().join("shop.toml")).unwrap();
        assert_eq!(cfg.shop.max_parallel, 9);
        assert_eq!(cfg.agent.max_turns, 12, "untouched defaults survive");
    }

    #[test]
    fn a_setting_is_written_into_the_boss_file_and_reloads() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().to_path_buf(), ..Paths::detect() };
        std::fs::write(paths.config_dir.join("shop.toml"), "# my shop\n[shop]\nmax_parallel = 3 # small box\n").unwrap();
        assert!(set_user(&paths, "shop.max_parallel", "6").unwrap());
        assert!(set_user(&paths, "shop.auto_approve_credits", "25").unwrap());
        assert!(set_user(&paths, "cheatsheet.mode", "\"popup\"").unwrap());
        assert!(!set_user(&paths, "shell.program", "\"x\"").unwrap(), "nothing outside the tunables is written");
        assert!(!set_user(&paths, "nonesuch", "1").unwrap());
        assert!(set_user(&paths, "shop.max_parallel", "many").is_err());
        let text = std::fs::read_to_string(paths.config_dir.join("shop.toml")).unwrap();
        assert!(text.contains("# my shop") && text.contains("# small box"), "{text}");
        let cfg: ShopConfig = load_toml(DEFAULT_SHOP, &paths.config_dir.join("shop.toml")).unwrap();
        assert_eq!((cfg.shop.max_parallel, cfg.cheatsheet.mode), (6, CheatsheetMode::Popup));
        assert_eq!(cfg.tune().auto_approve_credits, 25.0);
        assert_eq!(tunables(&cfg.tune()).len(), 6);
    }

    #[test]
    fn missing_user_file_keeps_defaults() {
        let cfg: ShopConfig = load_toml(DEFAULT_SHOP, Path::new("/nonexistent/shop.toml")).unwrap();
        assert_eq!(cfg.shop.autonomy, Autonomy::Delegate);
        assert_eq!(cfg.cheatsheet.mode, CheatsheetMode::Window);
    }
}

//! `shop.toml`. Defaults are the embedded file, so the TOML is the single
//! source. A user file at `~/.config/sweatshop/shop.toml` is deep merged on top.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

pub const DEFAULT_SHOP: &str = include_str!("../../../config/shop.toml");

#[derive(Clone, Debug, Deserialize)]
pub struct ShopConfig {
    pub shop: ShopSection,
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

impl ShopConfig {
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
    fn missing_user_file_keeps_defaults() {
        let cfg: ShopConfig = load_toml(DEFAULT_SHOP, Path::new("/nonexistent/shop.toml")).unwrap();
        assert_eq!(cfg.shop.autonomy, Autonomy::Delegate);
        assert_eq!(cfg.cheatsheet.mode, CheatsheetMode::Window);
    }
}

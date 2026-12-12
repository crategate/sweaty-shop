//! API keys. They live in one dotenv file, never in the repo, a log, or a shift.
//!
//! Loading order is the process environment, then `~/.config/llm/api-keys.env`.
//! The boss's convention. [shelf: kev/working-rules/env-edits-go-in-real-dotenv]

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Carries a key and refuses to print it.
#[derive(Clone)]
pub struct Secret(String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

impl std::fmt::Display for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

impl Secret {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Default)]
pub struct Secrets {
    values: HashMap<String, String>,
}

impl Secrets {
    pub fn dotenv_path() -> PathBuf {
        if let Ok(p) = std::env::var("SWEATSHOP_SECRETS_FILE") {
            return PathBuf::from(p);
        }
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config")
            .join("llm")
            .join("api-keys.env")
    }

    /// Process environment first, then the dotenv file.
    pub fn load() -> Self {
        let mut values = HashMap::new();
        for line in parse_dotenv(&Self::dotenv_path()) {
            values.entry(line.0).or_insert(line.1);
        }
        // A second pass so an exported variable wins over the file.
        for (k, v) in std::env::vars() {
            if is_key_name(&k) {
                values.insert(k, v);
            }
        }
        Secrets { values }
    }

    pub fn get(&self, name: &str) -> Option<Secret> {
        if name.is_empty() {
            return None;
        }
        self.values.get(name).filter(|v| !v.is_empty()).map(|v| Secret(v.clone()))
    }

    /// True when one of the loaded keys appears in the text. The value never leaves this struct.
    pub fn contains(&self, text: &str) -> bool {
        self.values.values().any(|v| v.len() >= 12 && text.contains(v.as_str()))
    }

    #[cfg(test)]
    pub(crate) fn for_test(pairs: &[(&str, &str)]) -> Secrets {
        Secrets { values: pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() }
    }

    /// Replace every known secret inside a string. Used before anything is
    /// logged or shown.
    pub fn redact(&self, text: &str) -> String {
        let mut out = text.to_string();
        for v in self.values.values() {
            if v.len() >= 12 && out.contains(v.as_str()) {
                out = out.replace(v.as_str(), "[redacted]");
            }
        }
        out
    }
}

/// Env var names that hold credentials. Child shells never see these, so
/// `printenv` has nothing to give away.
pub fn is_credential_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    !upper.starts_with("SWEATSHOP_")
        && ["KEY", "TOKEN", "SECRET", "PASSWD", "PASSWORD", "CREDENTIAL", "MNEMONIC", "PRIVATE"].iter().any(|w| upper.contains(w))
}

/// Env var names that look like credentials. Narrow on purpose.
fn is_key_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    (upper.contains("API_KEY") || upper.ends_with("_TOKEN") || upper.ends_with("_SECRET"))
        && !upper.starts_with("SWEATSHOP_")
}

/// Parse `KEY=value` and `export KEY=value` lines. Quotes are stripped.
fn parse_dotenv(path: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let line = line.strip_prefix("export ").unwrap_or(line);
            let (k, v) = line.split_once('=')?;
            if k.is_empty() || k.contains(' ') {
                return None;
            }
            let v = v.trim();
            let v = v.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(v);
            let v = v.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).unwrap_or(v);
            Some((k.trim().to_string(), v.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotenv_forms_parse() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("keys.env");
        std::fs::write(&p, "# c\nA=1\nexport B=\"two two\"\nC='x'\nBAD LINE\nD=\n").unwrap();
        let got = parse_dotenv(&p);
        assert_eq!(got, vec![("A".into(), "1".into()), ("B".into(), "two two".into()), ("C".into(), "x".into()), ("D".into(), String::new())]);
    }

    #[test]
    fn secret_never_prints() {
        let s = Secret("sk-abc".into());
        assert_eq!(format!("{s:?}"), "Secret([redacted])");
        assert_eq!(format!("{s}"), "[redacted]");
    }

    #[test]
    fn redact_scrubs_known_values() {
        let mut s = Secrets::default();
        s.values.insert("K".into(), "sk-abcdefghijkl".into());
        assert_eq!(s.redact("error with sk-abcdefghijkl inside"), "error with [redacted] inside");
        assert!(s.contains("the key is sk-abcdefghijkl"));
        assert!(!s.contains("short"));
    }

    #[test]
    fn credential_env_names_are_spotted_and_harmless_ones_are_not() {
        assert!(is_credential_name("OPENAI_API_KEY"));
        assert!(is_credential_name("KIMI_CODE_API_KEY"));
        assert!(is_credential_name("DB_PASSWORD"));
        assert!(is_credential_name("GPG_TOKEN"));
        assert!(!is_credential_name("PATH"));
        assert!(!is_credential_name("HOME"));
        assert!(!is_credential_name("SWEATSHOP_LOG"));
    }
}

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
    pub fn new(value: String) -> Secret {
        Secret(value)
    }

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

    /// Hold a new value for this process, whatever the file or the shell says.
    pub fn put(&mut self, name: &str, value: &str) {
        self.values.insert(name.to_string(), value.to_string());
    }

    /// Where a key comes from, and whether it is there.
    pub fn shell_or_file(name: &str) -> Source {
        let exported = std::env::var_os(name).is_some_and(|v| !v.is_empty());
        let filed = parse_dotenv(&Self::dotenv_path()).iter().any(|(k, v)| k == name && !v.is_empty());
        match (exported, filed) {
            (true, _) => Source::Shell,
            (false, true) => Source::File,
            (false, false) => Source::Missing,
        }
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

/// Where a key was read from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    /// An exported variable in the shell that started the Shop. It wins over the file.
    Shell,
    /// The key file.
    File,
    #[default]
    Missing,
}

impl Source {
    pub fn word(self) -> &'static str {
        match self {
            Source::Shell => "set, from your shell",
            Source::File => "set, in the key file",
            Source::Missing => "missing",
        }
    }

    pub fn is_set(self) -> bool {
        !matches!(self, Source::Missing)
    }
}

/// Write one key into the dotenv file. Its line is replaced or added, nothing
/// else in the file moves, and the file stays private to the boss. An empty
/// value clears it. The value is never logged and never returned.
pub fn set(name: &str, value: &str) -> std::io::Result<()> {
    write_key(&Secrets::dotenv_path(), name, value)
}

fn write_key(path: &Path, name: &str, value: &str) -> std::io::Result<()> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "a key needs a name of letters, digits, and underscores"));
    }
    if value.chars().any(|c| c.is_control()) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "a key is one line"));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let line = format!("{name}={}", value.trim());
    let mut found = false;
    let mut lines: Vec<String> = text
        .lines()
        .map(|raw| {
            let name_part = raw.trim().strip_prefix("export ").unwrap_or(raw.trim()).split_once('=').map(|(k, _)| k.trim());
            if name_part == Some(name) {
                found = true;
                line.clone()
            } else {
                raw.to_string()
            }
        })
        .collect();
    if !found {
        if !text.is_empty() && !text.ends_with('\n') {
            lines.push(String::new());
        }
        lines.push(line);
    }
    let mut out = lines.join("\n");
    out.push('\n');
    // Written beside the real file and renamed over it, so a crash leaves no half a key file.
    let tmp = path.with_extension("env.tmp");
    write_private(&tmp, out.as_bytes())?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// Write a file only the boss can read.
#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new().create(true).write(true).truncate(true).mode(0o600).open(path)?;
    file.write_all(bytes)
}

#[cfg(not(unix))]
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)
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
    fn a_key_is_swapped_into_the_file_and_nothing_else_moves() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keys.env");
        std::fs::write(&path, "# the boss's keys\nA=one\nexport B=\"two\"\n# a note\n").unwrap();
        write_key(&path, "B", " sk-new-key ").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "# the boss's keys\nA=one\nB=sk-new-key\n# a note\n", "the comment and the other key stay where they were");
        write_key(&path, "C", "three").unwrap();
        assert!(text_end(&path).ends_with("C=three\n"));
        write_key(&path, "C", "").unwrap();
        assert!(parse_dotenv(&path).iter().any(|(k, v)| k == "C" && v.is_empty()), "an empty value clears it");
        assert!(write_key(&path, "BAD NAME", "x").is_err() && write_key(&path, "A", "a\nb").is_err());
    }

    fn text_end(path: &std::path::Path) -> String {
        std::fs::read_to_string(path).unwrap()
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

//! A deterministic secret scrubber. Every Jev state passes through it, and so
//! does anything about to be logged. Patterns, not judgment.

use regex::Regex;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finding {
    /// A provider or platform key.
    Key,
    /// A private key block or a raw 64 byte key array.
    PrivateKey,
    /// A signed token.
    Token,
    /// An assignment line that looks like a credential.
    Assignment,
    /// A long hex run. Usually a hash, sometimes a key.
    Hex,
}

impl Finding {
    pub fn label(self) -> &'static str {
        match self {
            Finding::Key => "key",
            Finding::PrivateKey => "private key",
            Finding::Token => "token",
            Finding::Assignment => "credential assignment",
            Finding::Hex => "long hex",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScrubReport {
    pub clean: String,
    /// What was found, by kind, in order.
    pub findings: Vec<Finding>,
}

impl ScrubReport {
    pub fn is_clean(&self) -> bool {
        self.findings.is_empty()
    }
}

struct Rules {
    key: Regex,
    private_block: Regex,
    key_array: Regex,
    token: Regex,
    assignment: Regex,
    hex: Regex,
}

fn rules() -> &'static Rules {
    static RULES: OnceLock<Rules> = OnceLock::new();
    RULES.get_or_init(|| {
        Rules {
            key: Regex::new(r"(?i)\b(sk-[a-z]{0,6}-[A-Za-z0-9_\-]{12,}|gh[pousr]_[A-Za-z0-9]{20,}|xox[baprs]-[A-Za-z0-9\-]{10,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_\-]{30,}|hf_[A-Za-z0-9]{20,}|glpat-[A-Za-z0-9_\-]{12,}|nvapi-[A-Za-z0-9_\-]{20,})").unwrap(),
            private_block: Regex::new(r"-----BEGIN [A-Z ]*PRIVATE KEY-----(?s:.)*?-----END [A-Z ]*PRIVATE KEY-----|-----BEGIN [A-Z ]*PRIVATE KEY-----(?s:.)*").unwrap(),
            key_array: Regex::new(r"\[\s*\d{1,3}\s*(?:,\s*\d{1,3}\s*){63}\]").unwrap(),
            token: Regex::new(r"\beyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\b").unwrap(),
            assignment: Regex::new(r#"(?i)\b([a-z0-9_\-]*(?:api[_\-]?key|secret|token|passwd|password|private[_\-]?key|mnemonic|seed[_\-]?phrase)[a-z0-9_\-]*)["']?\s*[:=]\s*(?:"([^"\s]{6,})"|'([^'\s]{6,})'|([^\s"'\\]{12,}))"#).unwrap(),
            hex: Regex::new(r"\b[0-9a-fA-F]{40,}\b").unwrap(),
        }
    })
}

fn replace(r: &regex::Regex, text: &mut String, finding: Finding, findings: &mut Vec<Finding>, with: &str) {
    if r.is_match(text) {
        let count = r.find_iter(text).count();
        for _ in 0..count {
            findings.push(finding);
        }
        *text = r.replace_all(text, with).into_owned();
    }
}

/// Redact everything key-shaped and report what was found.
pub fn scrub(text: &str) -> ScrubReport {
    let r = rules();
    let mut out = text.to_string();
    let mut findings = Vec::new();
    replace(&r.private_block, &mut out, Finding::PrivateKey, &mut findings, "[private key block]");
    replace(&r.key_array, &mut out, Finding::PrivateKey, &mut findings, "[key array]");
    replace(&r.key, &mut out, Finding::Key, &mut findings, "[key]");
    replace(&r.token, &mut out, Finding::Token, &mut findings, "[token]");
    out = redact_assignments(&r.assignment, &out, &mut findings);
    replace(&r.hex, &mut out, Finding::Hex, &mut findings, "[hex]");
    ScrubReport { clean: out, findings }
}

/// Rewrite credential-looking assignments.
///
/// A quoted value of six or more characters always counts. A bare value counts
/// only at twelve or more characters with a digit in it, so ordinary code such
/// as `api_key: String` stays readable.
fn redact_assignments(re: &Regex, text: &str, findings: &mut Vec<Finding>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut count = 0;
    for caps in re.captures_iter(text) {
        let whole = caps.get(0).unwrap();
        let quoted = caps.get(2).or_else(|| caps.get(3));
        let bare = caps.get(4);
        let looks_like_a_secret = match (quoted, bare) {
            (Some(_), _) => true,
            (None, Some(bare)) => bare.as_str().chars().any(|c| c.is_ascii_digit()),
            _ => false,
        };
        if !looks_like_a_secret {
            continue;
        }
        out.push_str(&text[last..whole.start()]);
        out.push_str(&caps[1]);
        out.push_str("=[redacted]");
        last = whole.end();
        count += 1;
    }
    out.push_str(&text[last..]);
    for _ in 0..count {
        findings.push(Finding::Assignment);
    }
    out
}

/// Only the shapes of real keys. For shift files, where a hash is an id and a
/// line of code is not a credential.
pub fn scrub_keys(text: &str) -> String {
    let r = rules();
    let mut out = text.to_string();
    let mut findings = Vec::new();
    replace(&r.private_block, &mut out, Finding::PrivateKey, &mut findings, "[private key block]");
    replace(&r.key_array, &mut out, Finding::PrivateKey, &mut findings, "[key array]");
    replace(&r.key, &mut out, Finding::Key, &mut findings, "[key]");
    replace(&r.token, &mut out, Finding::Token, &mut findings, "[token]");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<Finding> {
        scrub(text).findings
    }

    #[test]
    fn provider_keys_are_caught() {
        let r = scrub("Authorization: Bearer sk-ms-4h4QSyup594N1CDAaFmQGFNl1A97Oz");
        assert_eq!(r.findings, vec![Finding::Key]);
        assert!(!r.clean.contains("4h4QS"));
        assert!(kinds("token ghp_abcdefghijklmnopqrstuvwxyz012345").contains(&Finding::Key));
    }

    #[test]
    fn private_key_blocks_and_arrays_are_caught() {
        assert_eq!(kinds("-----BEGIN RSA PRIVATE KEY-----\nMIIE\n-----END RSA PRIVATE KEY-----"), vec![Finding::PrivateKey]);
        let nums: Vec<String> = (0..64).map(|n| n.to_string()).collect();
        assert!(kinds(&format!("key: [{}]", nums.join(", "))).contains(&Finding::PrivateKey));
    }

    #[test]
    fn credential_lines_are_caught_in_both_namings() {
        assert_eq!(kinds("ZAI_API_KEY=abc123456789"), vec![Finding::Assignment]);
        assert_eq!(kinds("\"privateKey\": \"somethinglong\""), vec![Finding::Assignment]);
        assert!(scrub("ZAI_API_KEY=abc123456789").clean.contains("[redacted]"));
    }

    #[test]
    fn ordinary_code_and_text_pass_through_untouched() {
        let clean = "fn credits(input: u64) -> f64 { let path = \"src/main.rs\"; add(a, b) }\nA sha is fine: 12ab";
        let r = scrub(clean);
        assert!(r.is_clean(), "{:?}", r.findings);
        assert_eq!(r.clean, clean);
    }

    #[test]
    fn a_long_hash_is_redacted_not_blocked() {
        let r = scrub("commit 0123456789abcdef0123456789abcdef0123456789");
        assert_eq!(r.findings, vec![Finding::Hex]);
    }

    #[test]
    fn a_credential_assignment_is_redacted_and_ordinary_code_is_not() {
        let r = scrub("export ZAI_API_KEY=abc123456789");
        assert_eq!(r.findings, vec![Finding::Assignment]);
        assert_eq!(r.clean, "export ZAI_API_KEY=[redacted]");
        assert_eq!(kinds("let token = \"abc123def456\";"), vec![Finding::Assignment]);
        assert!(kinds("api_key_env: String").is_empty(), "a type annotation is code, not a credential");
        assert!(kinds("password = password.clone()").is_empty(), "a method call has no digit and is not a secret");
        assert!(kinds("pub secret: String").is_empty());
        assert!(kinds("SHORT=x").is_empty(), "a value under the bar is left alone");
    }
}

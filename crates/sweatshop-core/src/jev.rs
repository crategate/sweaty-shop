//! Native Jev client. One call is one state plus many atomic questions.
//!
//! A Jev answer is a cheap judgment and still a model call. It is never a rule.
//! Results are cached by input hash. A miss never blocks an agent.
//! [shelf: harness/judgment/jev-api]

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::scrub;
use crate::secrets::Secret;

#[derive(Clone, Debug, Serialize)]
pub struct Question {
    #[serde(rename = "type")]
    pub kind: String,
    pub instructions: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub criteria: Option<serde_json::Value>,
}

impl Question {
    /// Is this statement true. Returns a probability.
    pub fn noul(instructions: impl Into<String>) -> Self {
        Question { kind: "noul".into(), instructions: instructions.into(), criteria: None }
    }

    /// Pick one option. `options` is label to description, 2 to 255 of them.
    pub fn choice(instructions: impl Into<String>, options: Vec<(String, String)>) -> Self {
        Question {
            kind: "choice".into(),
            instructions: instructions.into(),
            criteria: Some(serde_json::to_value(options.into_iter().collect::<BTreeMap<_, _>>()).unwrap_or_default()),
        }
    }

    /// Grade on an ordered scale, lowest first. 2 to 10 levels.
    pub fn score(instructions: impl Into<String>, levels: Vec<String>) -> Self {
        Question { kind: "score".into(), instructions: instructions.into(), criteria: Some(serde_json::json!(levels)) }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Answer {
    pub noul: Option<f64>,
    pub choice: Option<String>,
    pub score: Option<f64>,
    pub confidence: Option<f64>,
    pub probabilities: Option<HashMap<String, f64>>,
}

impl Answer {
    /// True only when a noul answer clears the bar with room to spare.
    pub fn is_true(&self, bar: f64) -> bool {
        self.noul.is_some_and(|p| p >= bar)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum JevError {
    #[error("Jev is disabled in shop.toml")]
    Disabled,
    #[error("no Jev key. Set {0} in ~/.config/llm/api-keys.env")]
    NoKey(String),
    #[error("Jev timed out after {0} ms")]
    Timeout(u64),
    #[error("Jev http {0}. {1}")]
    Http(u16, String),
    #[error("Jev bad response. {0}")]
    Bad(String),
    /// The one refusal that comes before anything else. A shape can be missed.
    /// The boss's own key, by value, cannot be.
    #[error("refused. The state holds one of the boss's keys")]
    KnownSecret,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct ScrubBlocked(pub String);

pub struct JevOutcome {
    pub answers: BTreeMap<String, Answer>,
    pub report: scrub::ScrubReport,
    pub cached: bool,
    pub content_hash: String,
}

pub struct JevClient {
    http: reqwest::Client,
    url: String,
    model: String,
    key: Option<Secret>,
    key_env: String,
    timeout: Duration,
    enabled: bool,
    cache: Mutex<HashMap<String, String>>,
    /// The loaded keys, by value. A state holding one never leaves, whatever its shape.
    known: crate::secrets::Secrets,
}

#[derive(Deserialize)]
struct RawResponse {
    #[serde(default)]
    answers: BTreeMap<String, Answer>,
}

impl JevClient {
    pub fn new(http: reqwest::Client, cfg: &crate::config::JevSection, key: Option<Secret>, known: crate::secrets::Secrets) -> Self {
        JevClient {
            http,
            url: cfg.url.clone(),
            model: cfg.model.clone(),
            key,
            key_env: cfg.key_env.clone(),
            timeout: Duration::from_millis(cfg.timeout_ms),
            enabled: cfg.enabled,
            cache: Mutex::new(HashMap::new()),
            known,
        }
    }

    pub fn is_configured(&self) -> bool {
        self.enabled && self.key.is_some()
    }

    /// Ask many atomic questions about one state.
    ///
    /// A state holding one of the loaded keys is refused outright, before it is
    /// cached, scrubbed, or sent. Everything else is scrubbed first, so every
    /// key-shaped value is replaced before anything leaves this machine.
    pub async fn ask(
        &self,
        state: &str,
        questions: &BTreeMap<String, Question>,
    ) -> Result<(BTreeMap<String, Answer>, scrub::ScrubReport), JevError> {
        let got = self.ask_detailed(state, questions).await?;
        Ok((got.answers, got.report))
    }

    pub async fn ask_detailed(
        &self,
        state: &str,
        questions: &BTreeMap<String, Question>,
    ) -> Result<JevOutcome, JevError> {
        if self.known.contains(state) {
            return Err(JevError::KnownSecret);
        }
        if !self.enabled {
            return Err(JevError::Disabled);
        }
        let Some(key) = &self.key else {
            return Err(JevError::NoKey(self.key_env.clone()));
        };
        let report = scrub::scrub(state);
        let content_hash = format!("{:x}", Sha256::digest(report.clean.as_bytes()));
        let body = serde_json::json!({ "model": self.model, "state": report.clean, "questions": questions });
        let cache_key = format!("{:x}", Sha256::digest(body.to_string().as_bytes()));
        if let Some(hit) = self.cache.lock().ok().and_then(|c| c.get(&cache_key).cloned()) {
            return Ok(JevOutcome { answers: parse(&hit)?, report, cached: true, content_hash });
        }
        let raw = self.send(&body, key).await?;
        let answers = parse(&raw)?;
        if let Ok(mut c) = self.cache.lock() {
            c.insert(cache_key, raw);
        }
        Ok(JevOutcome { answers, report, cached: false, content_hash })
    }

    /// One TRUE or FALSE question. Returns the probability that it is true.
    pub async fn decide(&self, state: &str, instructions: &str) -> Result<(f64, scrub::ScrubReport), JevError> {
        let questions = BTreeMap::from([("decision".to_string(), Question::noul(instructions))]);
        let (mut answers, report) = self.ask(state, &questions).await?;
        let p = answers.remove("decision").and_then(|a| a.noul).unwrap_or(0.5);
        Ok((p, report))
    }

    async fn send(&self, body: &serde_json::Value, key: &Secret) -> Result<String, JevError> {
        let result = self
            .http
            .post(&self.url)
            .bearer_auth(key.expose())
            .timeout(self.timeout)
            .json(body)
            .send()
            .await;
        let resp = match result {
            Ok(r) => r,
            Err(e) if e.is_timeout() => return Err(JevError::Timeout(self.timeout.as_millis() as u64)),
            Err(e) => return Err(JevError::Bad(e.to_string())),
        };
        let status = resp.status();
        let text = resp.text().await.map_err(|e| JevError::Bad(e.to_string()))?;
        if !status.is_success() {
            return Err(JevError::Http(status.as_u16(), text.chars().take(300).collect()));
        }
        Ok(text)
    }
}

fn parse(raw: &str) -> Result<BTreeMap<String, Answer>, JevError> {
    let parsed: RawResponse = serde_json::from_str(raw).map_err(|e| JevError::Bad(format!("{e} in {}", raw.chars().take(200).collect::<String>())))?;
    Ok(parsed.answers)
}

/// The one Jev tool. Every agent has it and it never needs an approval.
/// A miss is an error string, never a stall.
pub struct JevTool;

impl JevTool {
    async fn run(&self, ctx: &crate::tools::ToolCtx, args: serde_json::Value) -> crate::tools::ToolOutput {
        let (Some(state), Some(questions)) = (args["state"].as_str(), args["questions"].as_array()) else {
            return crate::tools::ToolOutput::error("jev needs a state and a list of questions");
        };
        let questions: Vec<&str> = questions.iter().filter_map(|q| q.as_str()).take(8).collect();
        if state.is_empty() || questions.is_empty() {
            return crate::tools::ToolOutput::error("jev needs a state and at least one question");
        }
        let started = std::time::Instant::now();
        let mut map = BTreeMap::new();
        for (i, q) in questions.iter().enumerate() {
            map.insert(i.to_string(), Question::noul(*q));
        }
        let unit_kind = args["unit_kind"].as_str().unwrap_or("").chars().take(80).collect::<String>();
        match ctx.shop.jev.ask_detailed(state, &map).await {
            Ok(got) => {
                let (answers, report) = (&got.answers, &got.report);
                let ms = started.elapsed().as_millis() as u64;
                ctx.bus.publish(crate::event::Event::Jev {
                    agent: ctx.agent.clone(),
                    questions: questions.len(),
                    ms,
                    cached: got.cached,
                    records: questions.iter().enumerate().map(|(i, q)| crate::event::JevRecord {
                        question: scrub::scrub(q).clean,
                        outcome: answers.get(&i.to_string()).and_then(|a| a.noul.or(a.score)),
                        confidence: answers.get(&i.to_string()).and_then(|a| a.confidence),
                    }).collect(),
                    content_hash: got.content_hash,
                    unit_kind,
                    charge: None,
                });
                let mut out = String::new();
                for (i, q) in questions.iter().enumerate() {
                    let p = answers.get(&i.to_string()).and_then(|a| a.noul);
                    let reads = match p {
                        Some(p) if p >= 0.75 => "reads as true",
                        Some(p) if p <= 0.25 => "reads as false",
                        Some(_) => "a coin flip, do not act on it",
                        None => "no answer",
                    };
                    out.push_str(&format!("- {q}? {reads}{}\n", p.map(|p| format!(", probability {p:.2}")).unwrap_or_default()));
                }
                if !report.is_clean() {
                    out.push_str(&format!("[{} credential shaped value scrubbed before sending]\n", report.findings.len()));
                }
                out.push_str("A Jev answer is a cheap judgment, not a rule.");
                crate::tools::ToolOutput::ok(out, format!("jev, {} questions, {ms} ms", questions.len()))
            }
            Err(e) => crate::tools::ToolOutput::error(format!("Jev is unavailable. {e}")),
        }
    }
}

crate::tools::tool!(
    JevTool,
    "jev",
    "Ask cheap yes or no judgments about a text. Batch up to 8 in one call.",
    serde_json::json!({
        "type": "object",
        "properties": {
            "state": {"type": "string", "description": "The text to judge."},
            "questions": {"type": "array", "items": {"type": "string"}, "description": "Yes or no questions, one fact each."},
            "unit_kind": {"type": "string", "description": "Optional Work Order unit kind for deterministic reporting."}
        },
        "required": ["state", "questions"]
    })
);

pub fn tool() -> Option<std::sync::Arc<dyn crate::tools::Tool>> {
    Some(std::sync::Arc::new(JevTool))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn question_shapes_match_the_api() {
        let q = Question::noul("is this a test");
        assert_eq!(serde_json::to_value(&q).unwrap(), serde_json::json!({"type":"noul","instructions":"is this a test"}));
        let c = Question::choice("pick", vec![("a".into(), "first".into()), ("b".into(), "second".into())]);
        assert_eq!(c.criteria.unwrap()["a"], "first");
    }

    #[test]
    fn answers_parse_from_the_documented_shape() {
        let raw = r#"{"model":"jev-1.13","answers":{"decision":{"noul":0.82},"pick":{"choice":"a","confidence":0.6,"probabilities":{"a":0.7,"b":0.3}}}}"#;
        let a = parse(raw).unwrap();
        assert!(a["decision"].is_true(0.75));
        assert_eq!(a["pick"].choice.as_deref(), Some("a"));
    }

    #[test]
    fn near_half_is_not_true() {
        let a = Answer { noul: Some(0.52), ..Default::default() };
        assert!(!a.is_true(0.75), "a coin flip is never acted on");
    }

    /// A client with no key and Jev switched off. It never reaches the network,
    /// so which error comes back says which guard fired first.
    fn offline(known: crate::secrets::Secrets) -> JevClient {
        let cfg = crate::config::JevSection { enabled: false, url: String::new(), model: String::new(), key_env: "NONE".into(), timeout_ms: 1 };
        JevClient::new(reqwest::Client::new(), &cfg, None, known)
    }

    #[tokio::test]
    async fn a_state_holding_one_of_the_boss_keys_is_refused_before_anything_else() {
        // A shape no pattern knows. Only the value gives it away.
        let known = crate::secrets::Secrets::for_test(&[("ODD_ONE", "qzvxwutsrqponmlkjihg")]);
        let questions = BTreeMap::from([("q".to_string(), Question::noul("is this a test"))]);
        let err = offline(known).ask("the value is qzvxwutsrqponmlkjihg, judge it", &questions).await.unwrap_err();
        assert!(matches!(err, JevError::KnownSecret), "{err}");
    }

    #[tokio::test]
    async fn a_cache_hit_reports_its_status_and_scrubbed_content_hash() {
        let cfg = crate::config::JevSection { enabled: true, url: "http://127.0.0.1:1".into(), model: "jev-test".into(), key_env: "TEST".into(), timeout_ms: 1 };
        let client = JevClient::new(reqwest::Client::new(), &cfg, Some(Secret::new("test-key".into())), crate::secrets::Secrets::default());
        let questions = BTreeMap::from([("q".to_string(), Question::noul("is this deterministic"))]);
        let report = scrub::scrub("a cacheable state");
        let body = serde_json::json!({"model": client.model, "state": report.clean, "questions": questions});
        let cache_key = format!("{:x}", Sha256::digest(body.to_string().as_bytes()));
        client.cache.lock().unwrap().insert(cache_key, r#"{"answers":{"q":{"noul":0.9,"confidence":0.8}}}"#.into());
        let got = client.ask_detailed("a cacheable state", &questions).await.unwrap();
        assert!(got.cached);
        assert_eq!(got.content_hash, format!("{:x}", Sha256::digest(b"a cacheable state")));
        assert_eq!(got.answers["q"].noul, Some(0.9));
    }

    #[tokio::test]
    async fn a_clean_state_still_reaches_the_ordinary_checks() {
        let known = crate::secrets::Secrets::for_test(&[("ODD_ONE", "qzvxwutsrqponmlkjihg")]);
        let questions = BTreeMap::from([("q".to_string(), Question::noul("is this a test"))]);
        let err = offline(known).ask("a short value, qzvx, and nothing else", &questions).await.unwrap_err();
        assert!(matches!(err, JevError::Disabled), "the guard is by value and whole. {err}");
    }
}

//! Filesystem-first memory. Raw events are canonical; every generated artifact
//! can be rebuilt without a model. [shelf: memory/operations/closeout]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::Digest as _;

use crate::event::{Charge, Event};
use crate::secrets::Secrets;
use crate::shift::{ShiftMeta, ShiftStore};

pub mod context;
pub mod journal;
pub mod ratchet;
pub mod zcode;

pub const SCHEMA_VERSION: u32 = 1;
pub const RESUME_TOKENS: usize = 1_200;
pub const MAX_EVENT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_LIST: usize = 100;
const MAX_TEXT: usize = 2_000;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct EventRange {
    pub first: usize,
    pub last: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Evidence {
    pub text: String,
    #[serde(default)]
    pub events: EventRange,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct CheckEvidence {
    pub command: String,
    pub passed: bool,
    pub output: String,
    #[serde(default)]
    pub events: EventRange,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct QuestionEvidence {
    pub id: String,
    pub agent: String,
    pub ask: String,
    pub default: String,
    #[serde(default)]
    pub answer: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub resolved_at: Option<String>,
    #[serde(default)]
    pub events: EventRange,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Digest {
    #[serde(default = "schema_version")]
    pub version: u32,
    pub shift: String,
    pub created: String,
    pub cwd: String,
    pub objective: String,
    #[serde(default)]
    pub corrections: Vec<Evidence>,
    #[serde(default)]
    pub decisions: Vec<Evidence>,
    #[serde(default)]
    pub completed: Vec<Evidence>,
    #[serde(default)]
    pub pending: Vec<Evidence>,
    #[serde(default)]
    pub checks: Vec<CheckEvidence>,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub costs: Charge,
    #[serde(default)]
    pub questions: Vec<QuestionEvidence>,
    #[serde(default)]
    pub next_actions: Vec<String>,
    #[serde(default)]
    pub events: EventRange,
    #[serde(default)]
    pub corrupt_lines: usize,
}

fn schema_version() -> u32 {
    SCHEMA_VERSION
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MemoryCandidate {
    pub id: String,
    pub kind: String,
    pub statement: String,
    pub source_shift: String,
    #[serde(default)]
    pub events: EventRange,
    pub created: String,
    pub verification: String,
    #[serde(default)]
    pub supersedes: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct CandidateFile {
    #[serde(default = "schema_version")]
    pub version: u32,
    #[serde(default)]
    pub candidates: Vec<MemoryCandidate>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Debrief {
    #[serde(default = "schema_version")]
    pub version: u32,
    pub shift: String,
    pub mode: String,
    #[serde(default)]
    pub candidates: Vec<MemoryCandidate>,
    #[serde(default)]
    pub ratchet: Vec<ratchet::Proposal>,
    #[serde(default)]
    pub model_reply: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RollResult {
    pub digest: Digest,
    pub resume: String,
    pub journal_files: Vec<PathBuf>,
    pub current: PathBuf,
}

#[derive(Clone, Debug)]
struct RawLine {
    number: usize,
    event: Option<Event>,
}

fn cap(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn one_line(text: &str, max: usize) -> String {
    cap(&text.split_whitespace().collect::<Vec<_>>().join(" "), max)
}

fn push_capped<T>(list: &mut Vec<T>, value: T) {
    if list.len() < MAX_LIST {
        list.push(value);
    }
}

fn read_raw(store: &ShiftStore) -> Result<(Vec<RawLine>, usize)> {
    let path = store.dir.join("events.jsonl");
    if fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > MAX_EVENT_BYTES {
        bail!("{} exceeds the {} byte event-log cap", path.display(), MAX_EVENT_BYTES);
    }
    let file = fs::File::open(&path).with_context(|| format!("opening {}", path.display()))?;
    let mut lines = Vec::new();
    let mut corrupt = 0;
    for (index, line) in BufReader::new(file).lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Event>(&line) {
            Ok(event) => lines.push(RawLine { number: index + 1, event: Some(event) }),
            Err(_) => {
                corrupt += 1;
                lines.push(RawLine { number: index + 1, event: None });
            }
        }
    }
    Ok((lines, corrupt))
}

fn range(first: usize, last: usize) -> EventRange {
    EventRange { first, last }
}

fn evidence(raw: &RawLine, text: String) -> Evidence {
    Evidence { text: cap(&text, MAX_TEXT), events: range(raw.number, raw.number) }
}

fn marked(text: &str, marker: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| line.trim().strip_prefix(marker))
        .map(|line| line.trim_start_matches([':', ' ']).trim())
        .filter(|line| !line.is_empty())
        .map(|line| cap(line, MAX_TEXT))
        .collect()
}

fn correction(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    lower.starts_with("correction:") || lower.starts_with("actually,") || lower.starts_with("instead,") || lower.starts_with("no,")
}

pub fn build_digest(store: &ShiftStore, secrets: &Secrets) -> Result<Digest> {
    let meta = store.meta().unwrap_or(ShiftMeta { id: store.id.clone(), cwd: String::new(), created: String::new(), title: String::new() });
    let (raw, corrupt_lines) = read_raw(store)?;
    let mut digest = Digest {
        version: SCHEMA_VERSION,
        shift: store.id.clone(),
        created: meta.created,
        cwd: meta.cwd,
        objective: meta.title,
        corrupt_lines,
        ..Digest::default()
    };
    let mut files = BTreeSet::new();
    let mut questions: BTreeMap<String, QuestionEvidence> = BTreeMap::new();
    let mut unit_states: BTreeMap<String, (String, EventRange)> = BTreeMap::new();
    let mut call_commands: BTreeMap<String, String> = BTreeMap::new();
    let mut final_reply: Option<Evidence> = None;
    for line in &raw {
        let Some(event) = &line.event else { continue };
        match event {
            Event::User { text, shown, .. } if shown.is_none() => {
                let text = scrub_text(text, secrets);
                if correction(&text) {
                    push_capped(&mut digest.corrections, evidence(line, text));
                } else if digest.objective.is_empty() {
                    digest.objective = one_line(&text, 500);
                }
            }
            Event::Assistant { agent, text, stop, tool_calls, .. } => {
                for call in tool_calls.iter().filter(|call| matches!(call.tool.as_str(), "shell" | "bash")) {
                    if let Some(command) = call.arguments.get("command").or_else(|| call.arguments.get("cmd")).and_then(|value| value.as_str()) {
                        call_commands.insert(call.id.clone(), scrub_text(command, secrets));
                    }
                }
                let text = scrub_text(text, secrets);
                for decision in marked(&text, "DECISION") {
                    push_capped(&mut digest.decisions, evidence(line, decision));
                }
                for next in marked(&text, "NEXT") {
                    push_capped(&mut digest.next_actions, next);
                }
                for todo in marked(&text, "TODO") {
                    push_capped(&mut digest.pending, evidence(line, todo));
                }
                for note in marked(&text, "NOTES") {
                    push_capped(&mut digest.decisions, evidence(line, format!("Friction noted by {agent}: {note}")));
                }
                for done in marked(&text, "DONE") {
                    push_capped(&mut digest.completed, evidence(line, done));
                }
                let reply = text.lines().filter(|line| {
                    let line = line.trim();
                    !["DECISION", "NEXT", "TODO", "NOTES", "DONE"].iter().any(|marker| line.starts_with(marker))
                }).collect::<Vec<_>>().join(" ");
                if !reply.trim().is_empty() && matches!(stop, crate::event::StopReason::Stop) {
                    final_reply = Some(evidence(line, format!("{agent}: {}", one_line(&reply, 500))));
                }
            }
            Event::ToolResult { tool, ok, summary, call_id, .. } if matches!(tool.as_str(), "shell" | "bash") => {
                let name = call_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect::<String>();
                let output = fs::read_to_string(store.dir.join("tools").join(format!("{}.txt", &name[..name.len().min(80)]))).unwrap_or_else(|_| summary.clone());
                push_capped(&mut digest.checks, CheckEvidence {
                    command: one_line(call_commands.get(call_id).map(String::as_str).unwrap_or(summary), 500),
                    passed: *ok,
                    output: cap(&scrub_text(&output, secrets), MAX_TEXT),
                    events: range(line.number, line.number),
                });
            }
            Event::FileChange { path, .. } => {
                files.insert(scrub_text(path, secrets));
            }
            Event::Usage { charge, .. } => digest.costs += *charge,
            Event::Question { id, agent, ask, default } => {
                questions.insert(id.clone(), QuestionEvidence {
                    id: id.clone(),
                    agent: agent.0.clone(),
                    ask: scrub_text(ask, secrets),
                    default: scrub_text(default, secrets),
                    events: range(line.number, line.number),
                    ..QuestionEvidence::default()
                });
            }
            Event::QuestionResolved { id, answer, source, at } => {
                if let Some(question) = questions.get_mut(id) {
                    question.answer = Some(scrub_text(answer, secrets));
                    question.source = Some(source.clone());
                    question.resolved_at = Some(at.clone());
                    question.events.last = line.number;
                }
            }
            Event::WorkOrder { json } => {
                if let Some(goal) = json.pointer("/order/goal").and_then(|v| v.as_str()) {
                    digest.objective = one_line(&scrub_text(goal, secrets), 500);
                }
                let units = json.pointer("/order/units").and_then(|v| v.as_array());
                if let Some(progress) = json.get("progress").and_then(|v| v.as_array()) {
                    for (index, item) in progress.iter().enumerate() {
                        let id = units.and_then(|units| units.get(index)).and_then(|unit| unit.get("id")).and_then(|v| v.as_str()).unwrap_or("?");
                        let state = item.get("state").and_then(|v| v.as_str()).unwrap_or("pending");
                        unit_states.insert(id.to_string(), (state.to_string(), range(line.number, line.number)));
                    }
                }
            }
            Event::AgentStopped { agent, reason } if reason != "done" && reason != "stopped by the boss" => {
                push_capped(&mut digest.pending, evidence(line, format!("{agent} stopped: {reason}")));
            }
            _ => {}
        }
    }
    for (id, (state, events)) in unit_states {
        let accepted = matches!(state.as_str(), "merged" | "accepted");
        let item = Evidence { text: format!("Unit {id}: {state}"), events: events.clone() };
        if accepted {
            push_capped(&mut digest.completed, item);
            if let Some(path) = safe_segment(&id).then(|| store.dir.join("units").join(format!("{id}.json")))
                && let Ok(bytes) = fs::read(path)
            {
                if let Ok(result) = serde_json::from_slice::<context::UnitResult>(&bytes) {
                    for check in result.checks {
                        push_capped(&mut digest.checks, CheckEvidence {
                            command: check.command,
                            passed: check.passed,
                            output: scrub_text(&check.output, secrets),
                            events: events.clone(),
                        });
                    }
                }
            }
        } else {
            push_capped(&mut digest.pending, item);
        }
    }
    if let Some(reply) = final_reply {
        if digest.completed.is_empty() {
            push_capped(&mut digest.completed, reply);
        }
    }
    digest.files = files.into_iter().take(MAX_LIST).collect();
    digest.questions = questions.into_values().collect();
    for question in digest.questions.iter().filter(|q| q.answer.is_none()) {
        push_capped(&mut digest.next_actions, format!("Resolve {}: {}", question.id, question.ask));
    }
    if let (Some(first), Some(last)) = (raw.first(), raw.last()) {
        digest.events = range(first.number, last.number);
    }
    digest.costs = stable_charge(digest.costs);
    Ok(digest)
}

fn stable_charge(charge: Charge) -> Charge {
    fn stable(value: f64) -> f64 {
        if value.is_finite() { (value * 1_000_000_000.0).round() / 1_000_000_000.0 } else { value }
    }
    Charge { credits: stable(charge.credits), usd: stable(charge.usd) }
}

fn scrub_text(text: &str, secrets: &Secrets) -> String {
    crate::scrub::scrub_keys(&secrets.redact(text))
}

pub fn candidates(digest: &Digest) -> CandidateFile {
    let mut candidates = Vec::new();
    for (kind, items) in [("decision", &digest.decisions), ("correction", &digest.corrections)] {
        for item in items {
            let source = format!("{}:{}:{}", digest.shift, item.events.first, item.text);
            candidates.push(MemoryCandidate {
                id: format!("{:x}", sha2::Sha256::digest(source.as_bytes())),
                kind: kind.into(),
                statement: item.text.clone(),
                source_shift: digest.shift.clone(),
                events: item.events.clone(),
                created: digest.created.clone(),
                verification: if kind == "correction" { "boss_stated" } else { "unreviewed" }.into(),
                supersedes: None,
            });
        }
    }
    CandidateFile { version: SCHEMA_VERSION, candidates }
}

pub fn resume_capsule(digest: &Digest, max_tokens: usize) -> String {
    let mut text = format!(
        "# Resume {}\n\nObjective: {}\nShift: `{}`\nCreated: {}\n\n",
        digest.shift, digest.objective, digest.shift, digest.created
    );
    section(&mut text, "Corrections", digest.corrections.iter().map(|e| e.text.as_str()));
    section(&mut text, "Decisions", digest.decisions.iter().map(|e| e.text.as_str()));
    section(&mut text, "Completed", digest.completed.iter().map(|e| e.text.as_str()));
    section(&mut text, "Pending", digest.pending.iter().map(|e| e.text.as_str()));
    section(&mut text, "Checks", digest.checks.iter().map(|c| if c.passed { c.command.as_str() } else { c.output.as_str() }));
    section(&mut text, "Unresolved questions", digest.questions.iter().filter(|q| q.answer.is_none()).map(|q| q.ask.as_str()));
    section(&mut text, "Next actions", digest.next_actions.iter().map(String::as_str));
    text.push_str(&format!("\nSources: `{}` and `{}`. Raw events {}-{}.\n", "digest.json", "events.jsonl", digest.events.first, digest.events.last));
    clip_tokens(&text, max_tokens)
}

fn section<'a>(text: &mut String, title: &str, items: impl Iterator<Item = &'a str>) {
    let items: Vec<&str> = items.filter(|item| !item.is_empty()).collect();
    if items.is_empty() {
        return;
    }
    text.push_str(&format!("## {title}\n"));
    for item in items {
        text.push_str(&format!("- {}\n", one_line(item, 400)));
    }
    text.push('\n');
}

fn clip_tokens(text: &str, max_tokens: usize) -> String {
    let max = max_tokens * 4;
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(100)).collect();
    out.push_str("\n[Resume cap reached. Read digest.json for the rest.]\n");
    out
}

fn safe_segment(value: &str) -> bool {
    !value.is_empty() && Path::new(value).components().all(|part| matches!(part, Component::Normal(_))) && !value.contains('/')
}

pub fn confined(root: &Path, relative: &str) -> Result<PathBuf> {
    if relative.is_empty() || !Path::new(relative).components().all(|part| matches!(part, Component::Normal(_))) {
        bail!("unsafe memory path {relative:?}");
    }
    Ok(root.join(relative))
}

pub fn write_atomic(path: &Path, text: &str) -> Result<bool> {
    if fs::read_to_string(path).ok().as_deref() == Some(text) {
        return Ok(false);
    }
    let parent = path.parent().context("memory file has no parent")?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".{}.{}.tmp", path.file_name().unwrap_or_default().to_string_lossy(), std::process::id()));
    fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(true)
}

pub fn roll(store: &ShiftStore, shelf: &Path, secrets: &Secrets, book: &str) -> Result<RollResult> {
    if !safe_segment(book) {
        bail!("unsafe memory book {book:?}");
    }
    let digest = build_digest(store, secrets)?;
    let resume = resume_capsule(&digest, RESUME_TOKENS);
    let candidate_file = candidates(&digest);
    write_atomic(&store.dir.join("digest.json"), &format!("{}\n", serde_json::to_string_pretty(&digest)?))?;
    write_atomic(&store.dir.join("resume.md"), &resume)?;
    write_atomic(&store.dir.join("memory-candidates.json"), &format!("{}\n", serde_json::to_string_pretty(&candidate_file)?))?;
    let current = confined(shelf, &format!("{book}/current.md"))?;
    write_atomic(&current, &current_markdown(&digest, book))?;
    let journal_files = journal::roll_shift(store, shelf, secrets, book)?;
    Ok(RollResult { digest, resume, journal_files, current })
}

fn current_markdown(digest: &Digest, book: &str) -> String {
    let mut text = format!(
        "---\nname: current\ndescription: Current verified project state. Read before resuming engineering work.\nbook: {book}\nchapter: current\ninject: never\ngenerated_by: sweatshop memory\n---\n\n# Current\n\nLatest shift: `{}`. Generated from raw events; status replaces older status.\n\n",
        digest.shift
    );
    text.push_str(&format!("## Focus\n{}\n\n", digest.objective));
    section(&mut text, "Verified", digest.checks.iter().filter(|c| c.passed).map(|c| c.command.as_str()));
    section(&mut text, "Active failures and pending work", digest.pending.iter().map(|e| e.text.as_str()));
    section(&mut text, "Unresolved questions", digest.questions.iter().filter(|q| q.answer.is_none()).map(|q| q.ask.as_str()));
    section(&mut text, "Next actions", digest.next_actions.iter().map(String::as_str));
    text.push_str(&format!("Source: shift `{}`, events {}-{}.\n", digest.shift, digest.events.first, digest.events.last));
    clip_tokens(&text, 2_000)
}

pub fn default_book(cwd: &Path, shelf: &Path) -> String {
    let candidate = cwd.file_name().unwrap_or_default().to_string_lossy().to_string();
    if shelf.join(&candidate).is_dir() { candidate } else { "sweaty-shop".into() }
}

pub fn latest_store(data: &Path) -> Result<ShiftStore> {
    let meta = ShiftStore::list(data).into_iter().next().context("no shifts to resume")?;
    ShiftStore::open(data, &meta.id)
}

pub fn debrief(store: &ShiftStore, shelf: &Path, secrets: &Secrets, book: &str, data: &Path) -> Result<Debrief> {
    let rolled = roll(store, shelf, secrets, book)?;
    let candidate_file = candidates(&rolled.digest);
    let report = ratchet::report(data)?;
    let debrief = Debrief {
        version: SCHEMA_VERSION,
        shift: store.id.clone(),
        mode: "deterministic".into(),
        candidates: candidate_file.candidates,
        ratchet: report.proposals,
        model_reply: None,
    };
    write_atomic(&store.dir.join("debrief.json"), &format!("{}\n", serde_json::to_string_pretty(&debrief)?))?;
    Ok(debrief)
}

#[derive(Clone, Debug, Default)]
pub struct MemoryQuery {
    pub text: String,
    pub project: Option<String>,
    pub date: Option<String>,
    pub kind: Option<String>,
    pub shift: Option<String>,
    pub limit: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MemoryHit {
    pub shift: String,
    pub created: String,
    pub kind: String,
    pub text: String,
    pub source: PathBuf,
    pub score: usize,
}

pub fn search(data: &Path, secrets: &Secrets, query: &MemoryQuery) -> Result<Vec<MemoryHit>> {
    let terms = query.text.split_whitespace().map(str::to_ascii_lowercase).collect::<Vec<_>>();
    let project = query.project.as_deref().map(str::to_ascii_lowercase);
    let kind = query.kind.as_deref().map(str::to_ascii_lowercase);
    let mut hits = Vec::new();
    for meta in ShiftStore::list(data) {
        if query.shift.as_ref().is_some_and(|id| id != &meta.id) {
            continue;
        }
        if query.date.as_ref().is_some_and(|date| !meta.created.starts_with(date)) {
            continue;
        }
        if project.as_ref().is_some_and(|project| {
            let cwd = meta.cwd.to_ascii_lowercase();
            !cwd.contains(project) && Path::new(&meta.cwd).file_name().map(|name| name.to_string_lossy().to_ascii_lowercase()) != Some(project.clone())
        }) {
            continue;
        }
        let store = ShiftStore::open(data, &meta.id)?;
        let digest = build_digest(&store, secrets)?;
        let mut items = vec![("objective".to_string(), digest.objective.clone())];
        items.extend(digest.corrections.iter().map(|item| ("correction".into(), item.text.clone())));
        items.extend(digest.decisions.iter().map(|item| ("decision".into(), item.text.clone())));
        items.extend(digest.completed.iter().map(|item| ("completed".into(), item.text.clone())));
        items.extend(digest.pending.iter().map(|item| ("pending".into(), item.text.clone())));
        items.extend(digest.checks.iter().map(|item| ("check".into(), format!("{} {}", item.command, item.output))));
        items.extend(digest.questions.iter().map(|item| ("question".into(), format!("{} {}", item.ask, item.answer.clone().unwrap_or_default()))));
        items.extend(digest.next_actions.iter().map(|item| ("next".into(), item.clone())));
        for (item_kind, text) in items {
            if kind.as_ref().is_some_and(|kind| kind != &item_kind) {
                continue;
            }
            let lower = text.to_ascii_lowercase();
            if !terms.iter().all(|term| lower.contains(term)) {
                continue;
            }
            let score = terms.iter().map(|term| lower.matches(term).count()).sum();
            hits.push(MemoryHit {
                shift: meta.id.clone(),
                created: meta.created.clone(),
                kind: item_kind,
                text: one_line(&text, 500),
                source: store.dir.join("digest.json"),
                score,
            });
        }
    }
    hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| b.created.cmp(&a.created)).then_with(|| a.shift.cmp(&b.shift)).then_with(|| a.kind.cmp(&b.kind)));
    hits.truncate(if query.limit == 0 { 20 } else { query.limit.min(100) });
    Ok(hits)
}

pub fn verify(data: &Path, shelf: &Path, secrets: &Secrets) -> Result<Vec<String>> {
    let mut problems = Vec::new();
    for meta in ShiftStore::list(data) {
        let store = ShiftStore::open(data, &meta.id)?;
        let digest = match build_digest(&store, secrets) {
            Ok(digest) => digest,
            Err(error) => {
                problems.push(format!("{}: {error}", meta.id));
                continue;
            }
        };
        let path = store.dir.join("digest.json");
        match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Digest>(&bytes) {
                Ok(saved) if serde_json::to_string(&saved)? == serde_json::to_string(&digest)? => {}
                Ok(_) => problems.push(format!("{}: digest is stale", meta.id)),
                Err(error) => problems.push(format!("{}: invalid digest: {error}", meta.id)),
            },
            Err(_) => problems.push(format!("{}: digest.json is missing", meta.id)),
        }
        let resume = store.dir.join("resume.md");
        match fs::read_to_string(resume) {
            Ok(text) if crate::prompt::tokens(&text) > RESUME_TOKENS + 30 => problems.push(format!("{}: resume exceeds its cap", meta.id)),
            Ok(_) => {}
            Err(_) => problems.push(format!("{}: resume.md is missing", meta.id)),
        }
        if !resume_capsule(&digest, RESUME_TOKENS).contains(&digest.shift) {
            problems.push(format!("{}: resume lacks its source shift", meta.id));
        }
    }
    verify_maps(shelf, &mut problems)?;
    Ok(problems)
}

fn verify_maps(shelf: &Path, problems: &mut Vec<String>) -> Result<()> {
    for entry in walkdir(shelf, 4)?.into_iter().filter(|path| path.file_name().is_some_and(|name| name == "README.md")) {
        let text = fs::read_to_string(&entry)?;
        for line in text.lines().filter(|line| line.starts_with("- [")) {
            let Some(link) = line.split("](").nth(1).and_then(|rest| rest.split(')').next()) else { continue };
            if link.contains("://") || link.starts_with('#') {
                continue;
            }
            let target = entry.parent().unwrap_or(shelf).join(link);
            if !target.exists() {
                problems.push(format!("{}: broken map link {link}", entry.display()));
            }
        }
    }
    Ok(())
}

fn walkdir(root: &Path, depth: usize) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    if depth == 0 || !root.is_dir() {
        return Ok(out);
    }
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if path.is_dir() {
            out.extend(walkdir(&path, depth - 1)?);
        } else {
            out.push(path);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{StopReason, Usage};

    fn fixture() -> (tempfile::TempDir, ShiftStore, Secrets) {
        let dir = tempfile::tempdir().unwrap();
        let store = ShiftStore::create(dir.path(), Path::new("/tmp/project")).unwrap();
        store.set_title("Build memory").unwrap();
        store.append(&Event::User { id: "u1".into(), agent: "c-001".into(), text: "Build memory".into(), shown: None }).unwrap();
        store.append(&Event::User { id: "u2".into(), agent: "c-001".into(), text: "Correction: use JSONL, not a database".into(), shown: None }).unwrap();
        store.append(&Event::Assistant { id: "a1".into(), agent: "c-001".into(), model: "test".into(), reasoning: String::new(), text: "DECISION: Keep raw events canonical\nNOTES: repeated setup needs a script\nNEXT: verify resume".into(), tool_calls: vec![], usage: Usage::default(), stop: StopReason::Stop }).unwrap();
        store.append(&Event::Question { id: "q1".into(), agent: "c-001".into(), ask: "Which cap?".into(), default: "1200 tokens".into() }).unwrap();
        store.append(&Event::QuestionResolved { id: "q1".into(), answer: "1200 tokens".into(), source: "boss".into(), at: "2026-12-12T00:00:00Z".into() }).unwrap();
        store.append(&Event::FileChange { agent: "c-001".into(), call_id: "c1".into(), path: "/tmp/project/src/memory.rs".into(), patch: String::new(), added: 1, removed: 0, checkpoint: None, after: None }).unwrap();
        let secrets = Secrets::for_test(&[("KEY", "known-secret-value")]);
        (dir, store, secrets)
    }

    #[test]
    fn digest_resume_candidates_and_rolls_are_rebuildable() {
        let (dir, store, secrets) = fixture();
        let shelf = dir.path().join("shelf");
        let first = roll(&store, &shelf, &secrets, "project").unwrap();
        assert_eq!(first.digest.objective, "Build memory");
        assert_eq!(first.digest.corrections.len(), 1);
        assert_eq!(first.digest.questions[0].answer.as_deref(), Some("1200 tokens"));
        assert!(first.resume.contains("DECISION") == false);
        assert!(first.resume.contains("Keep raw events canonical"));
        assert_eq!(first.digest.events.first, 1);
        let before = fs::read(dir.path().join("shelf/project/current.md")).unwrap();
        roll(&store, &shelf, &secrets, "project").unwrap();
        assert_eq!(before, fs::read(dir.path().join("shelf/project/current.md")).unwrap());
        assert!(verify(dir.path(), &shelf, &secrets).unwrap().is_empty());
    }

    #[test]
    fn search_filters_and_latest_unit_state_stay_deterministic() {
        let (dir, store, secrets) = fixture();
        for state in ["running", "merged"] {
            store.append(&Event::WorkOrder { json: serde_json::json!({
                "order": {"goal": "Build memory", "units": [{"id": "memory"}]},
                "progress": [{"state": state}]
            }) }).unwrap();
        }
        let digest = build_digest(&store, &secrets).unwrap();
        assert_eq!(digest.completed.iter().filter(|item| item.text == "Unit memory: merged").count(), 1);
        assert!(!digest.pending.iter().any(|item| item.text.contains("Unit memory")));
        let hits = search(dir.path(), &secrets, &MemoryQuery {
            text: "JSONL database".into(),
            project: Some("project".into()),
            kind: Some("correction".into()),
            shift: Some(store.id.clone()),
            ..MemoryQuery::default()
        }).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(search(dir.path(), &secrets, &MemoryQuery { text: "JSONL".into(), kind: Some("pending".into()), ..MemoryQuery::default() }).unwrap().is_empty());
    }

    #[test]
    fn caps_redaction_paths_and_schema_defaults_hold() {
        let (dir, store, secrets) = fixture();
        store.append(&Event::User { id: "secret".into(), agent: "c-001".into(), text: "Correction: known-secret-value".into(), shown: None }).unwrap();
        let digest = build_digest(&store, &secrets).unwrap();
        assert!(!serde_json::to_string(&digest).unwrap().contains("known-secret-value"));
        assert!(confined(dir.path(), "../escape").is_err());
        assert!(resume_capsule(&digest, 2).len() < 200);
        let migrated: Digest = serde_json::from_value(serde_json::json!({
            "shift": "old-shift",
            "created": "2026-01-01T00:00:00Z",
            "cwd": "/tmp/project",
            "objective": "Old schema"
        })).unwrap();
        assert_eq!(migrated.version, SCHEMA_VERSION);
        assert!(migrated.questions.is_empty());
        assert!(migrated.checks.is_empty());
    }

    #[test]
    fn verification_compares_serialized_digest_not_float_bits() {
        let (dir, store, secrets) = fixture();
        store.append(&Event::Usage {
            agent: "c-001".into(),
            provider: "test".into(),
            model: "test".into(),
            effort: "high".into(),
            usage: Usage::default(),
            charge: Charge { credits: 41.293673500000004, usd: 0.0 },
        }).unwrap();
        roll(&store, &dir.path().join("shelf"), &secrets, "project").unwrap();
        let saved: Digest = serde_json::from_slice(&fs::read(store.dir.join("digest.json")).unwrap()).unwrap();
        assert_eq!(saved.costs, store_cost(&store, &secrets));
        assert_eq!(stable_charge(Charge { credits: 41.293673500000004, usd: 0.0 }).credits, 41.2936735);
        assert!(verify(dir.path(), &dir.path().join("shelf"), &secrets).unwrap().is_empty());
    }

    fn store_cost(store: &ShiftStore, secrets: &Secrets) -> Charge {
        build_digest(store, secrets).unwrap().costs
    }
}

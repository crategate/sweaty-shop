//! Tools. One trait, a registry, and the guards every tool shares.
//!
//! A tool outside the profile's capability set is never registered, so it does
//! not exist for that profile and its schema costs no tokens.
//! [shelf: kev/working-rules/token-efficient-agent-context]

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use serde_json::Value;

use crate::config::expand_tilde;
use crate::ctx::AppCtx;
use crate::event::{AgentId, Bus};
use crate::policy::{Answer, Rules, Verdict};
use crate::provider::ToolSpec;
use crate::scrub::Finding;
use crate::shift::ShiftStore;

pub mod bash;
pub mod fs;
pub mod question;
pub mod search;
pub mod shelf;
pub mod web;

/// Caps from `context-rules.md`. A tool never hands the model more than this.
pub const READ_LINES: usize = 2_000;
pub const READ_BYTES: usize = 50_000;
pub const SEARCH_HITS: usize = 100;
pub const SHELL_BYTES: usize = 30_000;
pub const HISTORY_BYTES: usize = 16_000;
const DIFF_BYTES: usize = 20_000;

/// Everything a tool needs. One per agent run.
pub struct ToolCtx {
    pub shop: Arc<AppCtx>,
    pub store: Arc<ShiftStore>,
    pub bus: Bus,
    pub agent: AgentId,
    /// Directories this agent may write. Empty means the whole project.
    pub scope: Vec<PathBuf>,
    /// Where this agent works. Commands run there and relative paths land there.
    pub home: PathBuf,
    pub rules: Arc<Rules>,
    /// Where a gate question goes. None means nobody can answer.
    pub approvals: Option<crate::policy::Approvals>,
    /// Set the moment a gate is refused. Interpreters ask for the rest of the run.
    pub strict: std::sync::atomic::AtomicBool,
}

pub type ToolFuture<'a> = Pin<Box<dyn Future<Output = ToolOutput> + Send + 'a>>;

pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;
    fn call<'a>(&'a self, ctx: &'a ToolCtx, args: Value) -> ToolFuture<'a>;
}

/// Implement [`Tool`] for a type that has an inherent `async fn run`.
macro_rules! tool {
    ($ty:ty, $name:literal, $desc:literal, $params:expr) => {
        impl $crate::tools::Tool for $ty {
            fn spec(&self) -> $crate::provider::ToolSpec {
                $crate::provider::ToolSpec::new($name, $desc, $params)
            }
            fn call<'a>(
                &'a self,
                ctx: &'a $crate::tools::ToolCtx,
                args: serde_json::Value,
            ) -> $crate::tools::ToolFuture<'a> {
                Box::pin(self.run(ctx, args))
            }
        }
    };
}
pub(crate) use tool;

/// Unwrap a result, or hand back the refusal as this tool's output.
macro_rules! or_return {
    ($result:expr) => {
        match $result {
            Ok(value) => value,
            Err(refusal) => return refusal,
        }
    };
}
pub(crate) use or_return;

#[derive(Clone, Debug)]
pub struct Change {
    pub path: PathBuf,
    pub patch: String,
    pub added: u64,
    pub removed: u64,
    /// Id of the stored pre-change content, for undo.
    pub checkpoint: Option<String>,
    /// Id of the content as written. Undo only runs on a file still in that state.
    pub after: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ToolOutput {
    pub ok: bool,
    /// What the model sees, already capped.
    pub content: String,
    /// One line for the Shop Floor and the shift log.
    pub summary: String,
    pub change: Option<Change>,
}

impl ToolOutput {
    pub fn ok(content: impl Into<String>, summary: impl Into<String>) -> Self {
        ToolOutput { ok: true, content: content.into(), summary: summary.into(), change: None }
    }

    pub fn error(content: impl Into<String>) -> Self {
        let content = content.into();
        let summary = content.lines().next().unwrap_or("").chars().take(120).collect();
        ToolOutput { ok: false, summary, content, change: None }
    }
}

/// The tools a capability set allows, in a stable order.
pub fn for_capabilities(caps: &[String]) -> Vec<Arc<dyn Tool>> {
    let has = |cap: &str| caps.iter().any(|c| c == cap);
    let mut tools: Vec<Arc<dyn Tool>> = Vec::new();
    if has("read") {
        tools.push(Arc::new(fs::Read));
        tools.push(Arc::new(fs::ListDir));
    }
    if has("search") {
        tools.push(Arc::new(search::Search));
    }
    if has("write") {
        tools.push(Arc::new(fs::Edit));
        tools.push(Arc::new(fs::Write));
    }
    if has("shell") {
        tools.push(Arc::new(bash::Bash));
    }
    if has("bookshelf") {
        tools.extend(shelf::tools());
    }
    if has("web") {
        tools.extend(web::tools());
    }
    if has("jev") {
        if let Some(t) = crate::jev::tool() {
            tools.push(t);
        }
    }
    // Every agent can raise a question. It is not a power over anything.
    tools.push(Arc::new(question::Question));
    tools
}

pub fn specs(tools: &[Arc<dyn Tool>]) -> Vec<ToolSpec> {
    tools.iter().map(|t| t.spec()).collect()
}

// ---- caps ----

/// Keep the start of a text and say what was cut.
pub fn cap_end(text: &str, max: usize, what: &str) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut cut = max;
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut out = text[..cut].to_string();
    out.push_str(&format!("\n[{what} cut here, {} more bytes]", text.len() - cut));
    out
}

/// Keep the head and the tail. The end of a command's output is usually the answer.
pub fn cap_middle(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut head = max / 2;
    while head > 0 && !text.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = text.len() - max / 2;
    while tail < text.len() && !text.is_char_boundary(tail) {
        tail += 1;
    }
    format!("{}\n[{} bytes cut from the middle]\n{}", &text[..head], tail - head, &text[tail..])
}

// ---- guards ----

/// Run a verdict past the boss. `Err` when the tool must not run.
pub async fn gate(
    ctx: &ToolCtx,
    tool: &str,
    verdict: Verdict,
    title: &str,
    detail: &str,
) -> Result<(), ToolOutput> {
    match verdict {
        Verdict::Allow => Ok(()),
        Verdict::Deny(reason) => {
            ctx.strict.store(true, std::sync::atomic::Ordering::Relaxed);
            Err(ToolOutput::error(format!("Refused. {reason}.")))
        }
        Verdict::Ask(reason) => {
            let answer = match &ctx.approvals {
                Some(approvals) => approvals.ask(&ctx.bus, &ctx.agent, tool, title, detail).await,
                None => Answer::Nobody,
            };
            if !matches!(answer, Answer::Yes) {
                ctx.strict.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            match answer {
                Answer::Yes => Ok(()),
                Answer::No => Err(ToolOutput::error(format!("The boss declined. {title} was not run."))),
                Answer::Nobody => Err(ToolOutput::error(format!(
                    "Not run. {reason}. This needs the boss and nobody can answer right now. Report it and carry on with what you can."
                ))),
            }
        }
    }
}

/// Names that hold credentials. No agent reads or writes them through a model.
pub(crate) fn is_credential_file(path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let lower = path.to_string_lossy().to_lowercase();
    name == ".env"
        || name.starts_with(".env.")
        || name.ends_with(".env")
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || name.ends_with(".keystore")
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || name.starts_with("id_ecdsa")
        || ["ntlm-hash", ".netrc", ".npmrc", ".pypirc", "credentials"].contains(&name.as_str())
        || ["/.ssh/", "/.aws/", "/.gnupg/", "/.config/llm/"].iter().any(|d| lower.contains(d))
}

/// `..` and `.` resolved without touching the disk, so a missing file works too.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Symlinks resolved as far as the path exists.
fn physical(path: &Path) -> PathBuf {
    if let Ok(c) = path.canonicalize() {
        return c;
    }
    let name = path.file_name().map(std::ffi::OsStr::to_os_string);
    match path.parent() {
        Some(parent) => match parent.canonicalize() {
            Ok(mut c) => {
                if let Some(name) = name {
                    c.push(name);
                }
                c
            }
            Err(_) => path.to_path_buf(),
        },
        None => path.to_path_buf(),
    }
}

/// Resolve a path against the project and apply the third gate. A credential
/// file is refused outright. Anything outside the project asks.
pub async fn resolve(ctx: &ToolCtx, raw: &str, write: bool) -> Result<PathBuf, ToolOutput> {
    let root = &ctx.shop.root;
    let joined = if raw.starts_with('~') {
        expand_tilde(raw)
    } else if Path::new(raw).is_absolute() {
        PathBuf::from(raw)
    } else {
        ctx.home.join(raw.trim_start_matches("./"))
    };
    let path = physical(&lexical(&joined));
    let shown = path.display().to_string();
    if path == crate::secrets::Secrets::dotenv_path() {
        return Err(ToolOutput::error("Refused. That is the key file. No agent reads it or writes it."));
    }
    if is_credential_file(&path) {
        return Err(ToolOutput::error(format!(
            "Refused. {shown} is a credential file. It is off limits to agents. If the boss wants it touched, he does it himself."
        )));
    }
    // A worktree counts as inside the project. So does the agent's own working directory.
    if !path.starts_with(root) && !path.starts_with(&ctx.home) {
        gate(ctx, "path", Verdict::Ask("outside the project".into()), &shown, &format!("{shown}, {}", if write { "write" } else { "read" }))
            .await?;
    }
    if write && !ctx.scope.is_empty() && !ctx.scope.iter().any(|dir| path.starts_with(dir)) {
        gate(ctx, "path", Verdict::Ask("outside the approved scope".into()), &shown, &format!("write {shown}")).await?;
    }
    Ok(path)
}

/// A path as the boss sees it. Relative to the project when inside it.
pub fn rel(ctx: &ToolCtx, path: &Path) -> String {
    match path.strip_prefix(&ctx.shop.root).or_else(|_| path.strip_prefix(&ctx.home)) {
        Ok(rel) => rel.display().to_string(),
        Err(_) => path.display().to_string(),
    }
}

/// Why a text is off limits to a model, when it is.
pub fn secret_in(shop: &AppCtx, text: &str) -> Option<String> {
    if shop.secrets.contains(text) {
        return Some("one of the boss's keys".into());
    }
    crate::scrub::scrub(text)
        .findings
        .iter()
        .find(|f| matches!(f, Finding::Key | Finding::PrivateKey | Finding::Token))
        .map(|f| format!("a {} that looks real", f.label()))
}

/// A unified diff, capped for the log.
pub fn diff(label: &str, old: &str, new: &str) -> (String, u64, u64) {
    use similar::ChangeTag;
    let d = similar::TextDiff::from_lines(old, new);
    let (from, to) = (format!("a/{label}"), format!("b/{label}"));
    let patch = d.unified_diff().context_radius(3).header(&from, &to).to_string();
    let added = d.iter_all_changes().filter(|c| c.tag() == ChangeTag::Insert).count() as u64;
    let removed = d.iter_all_changes().filter(|c| c.tag() == ChangeTag::Delete).count() as u64;
    (cap_end(&patch, DIFF_BYTES, "diff"), added, removed)
}

/// Write a file and record what it was before, so undo is one file read.
pub fn write_checked(ctx: &ToolCtx, raw: &str, path: &Path, old: &str, new: &str) -> Result<ToolOutput, ToolOutput> {
    let checkpoint = if path.exists() { ctx.store.checkpoint(old.as_bytes()).ok() } else { None };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| ToolOutput::error(format!("could not create the directory for {raw}. {e}")))?;
    }
    std::fs::write(path, new).map_err(|e| ToolOutput::error(format!("could not write {raw}. {e}")))?;
    let (patch, added, removed) = diff(&rel(ctx, path), old, new);
    let after = ctx.store.checkpoint(new.as_bytes()).ok();
    let mut content = format!("Wrote {raw}. {added} lines added, {removed} removed.");
    if old.is_empty() && !new.is_empty() {
        content = format!("Created {raw}. {added} lines.");
    }
    Ok(ToolOutput {
        ok: true,
        content,
        summary: format!("write {raw}  +{added} -{removed}"),
        change: Some(Change { path: path.to_path_buf(), patch, added, removed, checkpoint, after }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_cut_on_a_character_boundary_and_say_so() {
        let long = "é".repeat(1000);
        let cut = cap_end(&long, 101, "file");
        assert!(cut.starts_with("é"));
        assert!(cut.ends_with("more bytes]"));
        assert_eq!(cap_end("short", 100, "file"), "short");

        let mid = cap_middle(&format!("head{}tail", "x".repeat(1000)), 100);
        assert!(mid.starts_with("head") && mid.ends_with("tail") && mid.contains("cut from the middle"));
        assert_eq!(cap_middle("small", 100), "small");
    }

    #[test]
    fn credential_files_are_known_by_name() {
        for bad in [".env", "config/.env.local", "prod.env", "server.pem", "id_rsa", "~/.ssh/id_ed25519", "x/.aws/credentials", "~/.npmrc"] {
            assert!(is_credential_file(Path::new(bad)), "{bad}");
        }
        for fine in ["src/main.rs", "environment.md", "keynote.txt", ".envrc.d/keep"] {
            assert!(!is_credential_file(Path::new(fine)), "{fine}");
        }
    }

    #[test]
    fn every_agent_can_raise_a_question_and_nothing_else_comes_free() {
        let names = |caps: &[&str]| specs(&for_capabilities(&caps.iter().map(|c| c.to_string()).collect::<Vec<_>>())).into_iter().map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(names(&[]), ["question"], "a profile with no capabilities can still ask");
        let full = names(&["read", "search", "write", "shell", "bookshelf", "web", "jev"]);
        assert_eq!(full.iter().filter(|n| *n == "question").count(), 1);
        assert_eq!(full.last().unwrap(), "question", "it sits last, so nothing else moves");
    }

    #[test]
    fn lexical_climbs_without_the_disk() {
        assert_eq!(lexical(Path::new("/a/b/../c/./d")), PathBuf::from("/a/c/d"));
    }

    #[test]
    fn a_diff_counts_added_and_removed_lines() {
        let (patch, added, removed) = diff("f.txt", "one\ntwo\n", "one\nTWO\nthree\n");
        assert!(patch.starts_with("--- a/f.txt\n+++ b/f.txt"), "{patch}");
        assert_eq!((added, removed), (2, 1), "a changed line is one removed and one added");
    }
}

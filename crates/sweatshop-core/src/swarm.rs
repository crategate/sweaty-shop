//! The swarm. One approved Work Order, run to its checks.
//!
//! Every unit gets its own worktree and a fresh contractor that can prompt
//! nobody. The harness runs each check itself, the unit's lead accepts the work
//! before it moves, Peter and Vex follow where the unit calls for them, and a
//! verified unit comes back in dependency order. Every git call here is harness
//! code. No model ever commits or merges.
//! [shelf: sweaty-shop/manual/work-modes]

use std::collections::HashSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;

use crate::agent::{self, AgentSpec, RunSummary};
use crate::catalog::Billing;
use crate::ctx::AppCtx;
use crate::event::{Bus, Charge, Event};
use crate::planning::{AUDIT, REVIEW};
use crate::router::{self, Outcome, Pick};
use crate::shift::{now, ShiftStore};
use crate::workorder::{card, Check, Merge, Priced, Plan, Size, Stage, State, Status, Unit, MAX_ATTEMPTS};

/// Where the worktrees live, under the project.
pub const WORKTREES: &str = ".sweatshop/worktrees";
/// And a reviewer for one gate.
const REVIEW_TURNS: u32 = 8;
/// How much of a diff and of a failed check rides into a prompt.
const PATCH_CHARS: usize = 12_000;
const TAIL_BYTES: usize = 2_500;

pub fn branch(unit: &str) -> String {
    format!("sweatshop/{unit}")
}

pub fn worktree(root: &Path, unit: &str) -> PathBuf {
    root.join(WORKTREES).join(unit)
}

// ---- who does the work ----

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One model run. The Shop uses the real agent loop. A test hands back scripted
/// runs, so the whole swarm is proven without spending a credit.
pub trait Labor: Send + Sync {
    fn run(&self, spec: AgentSpec, token: CancellationToken) -> BoxFuture<'_, RunSummary>;
}

/// The real thing. Nobody can answer a gate inside an approved order.
pub struct Agents {
    pub shop: Arc<AppCtx>,
    pub store: Arc<ShiftStore>,
    pub bus: Bus,
}

impl Labor for Agents {
    fn run(&self, spec: AgentSpec, token: CancellationToken) -> BoxFuture<'_, RunSummary> {
        Box::pin(agent::run(self.shop.clone(), self.store.clone(), self.bus.clone(), None, spec, token))
    }
}

// ---- git, all of it harness code ----

async fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    git_with(dir, args, None).await
}

async fn git_with(dir: &Path, args: &[&str], input: Option<&str>) -> Result<String, String> {
    let mut command = tokio::process::Command::new("git");
    command
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .kill_on_drop(true)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        let _ = stdin.write_all(input.as_bytes()).await;
    }
    let out = child.wait_with_output().await.map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() { Ok(text) } else { Err(text.trim().to_string()) }
}


/// Who commits. The repo's own identity, or the Shop's when the repo has none.
async fn identity(root: &Path) -> [String; 4] {
    async fn setting(root: &Path, key: &str) -> Option<String> {
        git(root, &["config", "--get", key]).await.ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
    }
    let name = setting(root, "user.name").await.unwrap_or_else(|| "Sweaty Shop".into());
    let email = setting(root, "user.email").await.unwrap_or_else(|| "shop@localhost".into());
    ["-c".into(), format!("user.name={name}"), "-c".into(), format!("user.email={email}")]
}

/// A commit of the working tree as it stands, untracked files included. It sits
/// on no branch, and the boss's index and files are never touched.
async fn snapshot(root: &Path, head: &str) -> Result<String, String> {
    let index = std::env::temp_dir().join(format!("sweatshop-index-{}-{}", std::process::id(), crate::shift::new_id("x")));

    /// One git call against the temporary index.
    async fn step(root: &Path, index: &Path, args: &[&str]) -> Result<String, String> {
        let out = tokio::process::Command::new("git").args(args).current_dir(root).env("GIT_INDEX_FILE", index).stdin(Stdio::null()).output().await;
        match out {
            Ok(out) if out.status.success() => Ok(String::from_utf8_lossy(&out.stdout).trim().to_string()),
            Ok(out) => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
            Err(e) => Err(e.to_string()),
        }
    }
    let made = async {
        step(root, &index, &["read-tree", "HEAD"]).await?;
        step(root, &index, &["add", "-A", "--", "."]).await?;
        let tree = step(root, &index, &["write-tree"]).await?;
        let full = vec!["commit-tree", &tree, "-p", head, "-m", "Sweaty Shop snapshot of the working tree"];
        step(root, &index, &full).await
    }
    .await;
    let _ = std::fs::remove_file(&index);
    made
}

/// What the project looked like when the order started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Base {
    /// The commit a unit cut now would start from. HEAD, or a snapshot when the boss has uncommitted work.
    pub commit: String,
    /// The boss's tree as it stands.
    pub dirty: bool,
}

/// Read the project once, before any unit starts.
pub async fn base(root: &Path) -> Result<Base, String> {
    git(root, &["rev-parse", "--is-inside-work-tree"]).await.map_err(|_| "the swarm needs a git repo, and this folder is not one".to_string())?;
    let head = git(root, &["rev-parse", "HEAD"]).await.map_err(|_| "the repo has no commits. Commit once first".to_string())?.trim().to_string();
    // The Shop's worktrees are its own scratch space. They never show in a status.
    let exclude = git(root, &["rev-parse", "--git-path", "info/exclude"]).await.unwrap_or_default();
    let exclude = root.join(exclude.trim());
    let text = std::fs::read_to_string(&exclude).unwrap_or_default();
    if !text.lines().any(|line| line.trim() == ".sweatshop/") {
        if let Some(parent) = exclude.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&exclude, format!("{text}\n.sweatshop/\n"));
    }
    let dirty = !git(root, &["status", "--porcelain"]).await.unwrap_or_default().trim().is_empty();
    let commit = if dirty { snapshot(root, head.trim()).await? } else { head.trim().to_string() };
    Ok(Base { commit, dirty })
}

/// The project as it stands right now. HEAD, or a fresh snapshot when the tree is dirty.
///
/// Every unit is cut from here when it starts, never from one commit fixed at
/// the start of the order. Live, a unit that depended on another could not find
/// work that had already merged, and its contractor burned its turns looking.
async fn current(root: &Path) -> Result<String, String> {
    let head = git(root, &["rev-parse", "HEAD"]).await?;
    let dirty = !git(root, &["status", "--porcelain"]).await.unwrap_or_default().trim().is_empty();
    if dirty { snapshot(root, head.trim()).await } else { Ok(head.trim().to_string()) }
}

/// Cut a worktree for a unit off the base. One that is already there is kept,
/// so an attempt that starts again keeps its work.
async fn cut(root: &Path, unit: &str, base: &str, fresh: bool) -> Result<PathBuf, String> {
    let path = worktree(root, unit);
    let shown = path.display().to_string();
    if path.exists() && !fresh {
        return Ok(path);
    }
    if path.exists() {
        let _ = git(root, &["worktree", "remove", "--force", &shown]).await;
    }
    let _ = git(root, &["branch", "-D", &branch(unit)]).await;
    std::fs::create_dir_all(root.join(WORKTREES)).map_err(|e| e.to_string())?;
    git(root, &["worktree", "add", "-b", &branch(unit), &shown, base]).await?;
    Ok(path)
}

/// Commit a unit's own files on its branch. Scope files only, or everything when
/// the unit has no scope. False when there was nothing to commit.
async fn commit(path: &Path, files: &[String], message: &str, root: &Path) -> Result<bool, String> {
    let id = identity(root).await;
    let mut add: Vec<&str> = vec!["-c", &id[1], "-c", &id[3], "-c", "commit.gpgsign=false", "add"];
    // `-A` is a flag. After `--` git reads it as a path and finds none. Live, a
    // unit that only verified the work could not be recorded.
    if files.is_empty() { add.push("-A") } else {
        add.push("--");
        add.extend(files.iter().map(String::as_str));
    }
    git(path, &add).await?;
    let out = git(path, &["-c", &id[1], "-c", &id[3], "-c", "commit.gpgsign=false", "commit", "-m", message]).await;
    match out {
        Ok(_) => Ok(true),
        // An empty message from a branch with nothing staged still ends in a code.
        Err(why) if why.contains("nothing to commit") || why.contains("nothing added") => Ok(false),
        Err(why) => Err(why),
    }
}

/// What changed on a branch since the base, as a reviewer reads it.
async fn patch(path: &Path, base: &str) -> String {
    let full = git(path, &["diff", base]).await.unwrap_or_default();
    cap(&full, PATCH_CHARS)
}

fn cap(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut cut = max;
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}\n[the diff is cut here, {} more bytes. Read the rest in the working tree]", &text[..cut], text.len() - cut)
}

fn tail(text: &str) -> String {
    let bytes = text.as_bytes();
    let from = bytes.len().saturating_sub(TAIL_BYTES);
    let mut from = from;
    while from < bytes.len() && !text.is_char_boundary(from) {
        from += 1;
    }
    text[from..].trim_end().to_string()
}

/// Files a merge left in conflict.
async fn conflicts(dir: &Path) -> Vec<String> {
    git(dir, &["diff", "--name-only", "--diff-filter=U"]).await.unwrap_or_default().lines().map(str::to_string).collect()
}

// ---- the check ----

/// What a check said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    pub ok: bool,
    pub output: String,
}

/// The tools a contractor gets. Its unit is narrow, and anything wider is a
/// walk it does not need. Live, one opened the bookshelf and the repo history
/// before it had written a line.
const LEAN: &[&str] = &["read", "list_dir", "search", "edit", "write", "bash", "question", "jev"];

/// Run a unit's check where the unit worked. The harness runs it, and its exit
/// code is the only thing that says a unit is done.
pub async fn check(dir: &Path, cwd: &str, argv: &[String], timeout: Duration) -> Checked {
    let Some(program) = argv.first() else {
        return Checked { ok: false, output: "the check has no command".into() };
    };
    let mut command = tokio::process::Command::new(program);
    command
        .args(&argv[1..])
        .current_dir(dir.join(cwd.trim_start_matches("./")))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let spawned = command.spawn();
    tokio::time::timeout(timeout, async { spawned?.wait_with_output().await }).await.map(|out| match out {
        Ok(out) => Checked { ok: out.status.success(), output: tail(&format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))) },
        Err(e) => Checked { ok: false, output: format!("the check could not run {program}. {e}") },
    }).unwrap_or(Checked { ok: false, output: format!("the check timed out after {} seconds", timeout.as_secs()) })
}

// ---- the gates ----

/// The verdict a reviewer marked. The last `VERDICT:` line wins.
pub fn verdict(text: &str) -> Option<bool> {
    let line = text.lines().map(str::trim).rev().find(|line| line.to_ascii_uppercase().starts_with("VERDICT:"))?;
    let word = line.split_once(':').map_or("", |(_, rest)| rest.trim()).to_ascii_lowercase();
    if ["accept", "pass", "approve"].iter().any(|w| word.starts_with(w)) {
        Some(true)
    } else if ["reopen", "reject", "fail"].iter().any(|w| word.starts_with(w)) {
        Some(false)
    } else {
        None
    }
}

/// What a reviewer wrote above the verdict. That is the finding.
pub fn findings(text: &str) -> String {
    let kept: Vec<&str> = text.lines().filter(|line| !line.trim().to_ascii_uppercase().starts_with("VERDICT:")).collect();
    cap(kept.join("\n").trim(), PATCH_CHARS)
}

fn role(stage: Stage) -> &'static str {
    match stage {
        Stage::Lead => "You are the lead on this unit. Accept it only if the outcome holds and the check means what it says. Never fix anything. Accept it or send it back.",
        Stage::Polish => "You are QA on this unit. Try to break it. Every view, every input, every edge. Run what can be run and read the rest. Nothing is fine. It is either blocking or not blocking. Reopen it on anything blocking.",
        _ => "You are security on this unit. Read only. Find the cheap vulnerability in a rushed deliverable. Every finding gets a severity and a reproduction. Reopen it on anything high. Trust nothing, including the spec.",
    }
}

/// A reviewer's brief. Fresh context, the diff, the check, and one line to end on.
pub fn review_prompt(stage: Stage, unit: &Unit, goal: &str, path: &Path, patch: &str) -> String {
    let mut out = format!(
        "{}\n\nUnit {}: {}\nGoal of the whole order: {goal}\nOutcome: {}\nCheck: {}\n",
        role(stage),
        unit.id,
        unit.title,
        unit.outcome,
        unit.check.text()
    );
    match &unit.check {
        Check::Command { .. } => out.push_str("The check passed. The harness ran it.\n"),
        Check::Judge { criterion } => out.push_str(&format!("The check is a judgment and it is yours to make. {criterion}\n")),
    }
    out.push_str(&format!(
        "\nThe work is in {} on branch {}. Read the diff, then the files around it, and run what you need. Everything you need is in that folder, so stay in it. You have {REVIEW_TURNS} turns, and a review that walks the repo history spends them on nothing. A command the policy refuses stays refused, so carry on with what you can run.\n\n## The diff from where the branch started\n\n{patch}\n\nEnd with one line and nothing after it.\nVERDICT: accept\nor\nVERDICT: reopen\n\nA finding needs steps, what happened, and what should have happened. Write the findings above that line.\n",
        path.display(),
        branch(&unit.id)
    ));
    out
}

// ---- windows and ceilings ----

/// How full a model's provider is, as a share of its fullest window, and when
/// that window frees up.
pub fn room(shop: &AppCtx, model: &str, at: DateTime<Utc>) -> (f64, Option<DateTime<Utc>>) {
    let Some(provider) = shop.catalog.model(model).and_then(|m| shop.catalog.provider_of(m)) else {
        return (0.0, None);
    };
    let Some(quota) = shop.catalog.quota(provider) else {
        return (0.0, None);
    };
    let spent = |window: chrono::Duration| shop.ledger.window(at - window).get(&provider.id).copied().unwrap_or_default().credits;
    let frees = |window: chrono::Duration| shop.ledger.oldest_since(at - window).map(|t| t + window);
    let share = |used: f64, quota: f64| if quota > 0.0 { used / quota } else { 0.0 };
    let (five, week) = (share(spent(chrono::Duration::hours(5)), quota.five_hour), share(spent(chrono::Duration::days(7)), quota.weekly));
    if week >= five { (week, frees(chrono::Duration::days(7))) } else { (five, frees(chrono::Duration::hours(5))) }
}

/// What a window's fullness means for the next run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Room {
    /// There is room.
    Go,
    /// Nearly full. With failover on, the work moves to a provider with room.
    Move,
    /// Empty. The unit waits for the window to free.
    Wait,
}

pub fn decide(share: f64, headroom: f64) -> Room {
    if share >= 1.0 {
        Room::Wait
    } else if share >= headroom {
        Room::Move
    } else {
        Room::Go
    }
}

/// A ceiling the order passed. Any one of them ends it.
#[derive(Clone, Debug, PartialEq)]
pub enum Breach {
    Credits(f64),
    Dollars(f64),
    Turns(u32),
    Minutes(u32),
}

impl Breach {
    pub fn text(&self) -> String {
        match self {
            Breach::Credits(spent) => format!("the credit ceiling. {spent:.3} credits spent"),
            Breach::Dollars(spent) => format!("the dollar ceiling. ${spent:.4} spent"),
            Breach::Turns(took) => format!("the turn ceiling. {took} model turns taken"),
            Breach::Minutes(took) => format!("the time ceiling. {took} minutes gone"),
        }
    }
}

pub fn breach(plan: &Plan, elapsed: Duration) -> Option<Breach> {
    let spent = plan.spent();
    let ceiling = plan.order.ceiling;
    if ceiling.credits > 0.0 && spent.credits > ceiling.credits {
        Some(Breach::Credits(spent.credits))
    } else if ceiling.usd > 0.0 && spent.usd > ceiling.usd {
        Some(Breach::Dollars(spent.usd))
    } else if ceiling.turns > 0 && plan.turns() > ceiling.turns {
        Some(Breach::Turns(plan.turns()))
    } else if ceiling.minutes > 0 && elapsed.as_secs() / 60 > ceiling.minutes as u64 {
        Some(Breach::Minutes((elapsed.as_secs() / 60) as u32))
    } else {
        None
    }
}

// ---- the loop ----

/// What the boss asks of a running swarm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Bring one accepted unit back. Only with `merge = ask`.
    Merge(usize),
}

/// A running swarm. Stop it, or send it a command.
pub struct Handle {
    pub token: CancellationToken,
    pub commands: mpsc::UnboundedSender<Command>,
    pub done: JoinHandle<Plan>,
}

impl Handle {
    pub fn merge(&self, index: usize) {
        let _ = self.commands.send(Command::Merge(index));
    }
}

/// Run an approved order. One task owns the plan and publishes a snapshot on
/// every change.
pub async fn start(shop: Arc<AppCtx>, store: Arc<ShiftStore>, bus: Bus, plan: Plan, lines: Vec<Priced>, token: CancellationToken) -> Result<Handle, String> {
    // It checks for a repo with a commit, and keeps the Shop's worktrees out of a status.
    base(&shop.root).await?;
    let (tx, rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(drive(Arc::new(Agents { shop: shop.clone(), store: store.clone(), bus: bus.clone() }), shop, store, bus, plan, lines, token.clone(), rx));
    Ok(Handle { token, commands: tx, done: task })
}

#[allow(clippy::too_many_arguments)]
pub async fn drive(
    labor: Arc<dyn Labor>,
    shop: Arc<AppCtx>,
    store: Arc<ShiftStore>,
    bus: Bus,
    mut plan: Plan,
    lines: Vec<Priced>,
    token: CancellationToken,
    commands: mpsc::UnboundedReceiver<Command>,
) -> Plan {
    let started = Instant::now();
    // Anyone the log says was running was cut off when the shop closed.
    let resume = plan.status == Status::Running;
    for progress in &mut plan.progress {
        if matches!(progress.state, State::Running | State::Review) {
            progress.state = State::Pending;
            progress.note = Some("the shop closed while this one was working. It starts again where it stood".into());
        }
    }
    plan.status = Status::Running;
    let runs = token.child_token();
    let next_badge = next_contractor(&store);
    let mut swarm = Swarm {
        labor,
        shop,
        store,
        bus,
        plan,
        lines,
        tasks: JoinSet::new(),
        slots: Vec::new(),
        parked: HashSet::new(),
        checks: std::collections::HashMap::new(),
        pending_merge: None,
        badge: next_badge,
        started,
        resume,
        runs,
        commands,
    };
    swarm.slots = vec![None; swarm.plan.order.units.len()];
    swarm.publish();

    let mut wake: Option<tokio::time::Instant> = None;
    let mut said_park = false;
    loop {
        if token.is_cancelled() {
            swarm.runs.cancel();
            swarm.drain().await;
            swarm.halt("stopped by the boss");
            break;
        }
        if let Some(why) = breach(&swarm.plan, started.elapsed()) {
            swarm.note(format!("the order stopped at {}", why.text()));
            swarm.runs.cancel();
            swarm.drain().await;
            swarm.halt(&why.text());
            break;
        }
        // A window may have freed since the last round.
        swarm.parked.clear();
        if swarm.plan.order.merge == Merge::Auto {
            let ready = swarm.plan.mergeable();
            for index in ready {
                swarm.bring_back(index).await;
            }
        }
        swarm.pending_merge = None;
        swarm.launch().await;
        if swarm.tasks.is_empty() {
            let waiting = swarm.plan.order.merge == Merge::Ask && !swarm.plan.mergeable().is_empty();
            if !waiting && swarm.parked.is_empty() {
                swarm.finish(Status::Done);
                break;
            }
            if !swarm.parked.is_empty() {
                if !said_park {
                    let until = swarm.park_until().map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_else(|| "soon".into());
                    swarm.note(format!("{} unit{} wait for a window to free, until {until}", swarm.parked.len(), if swarm.parked.len() == 1 { "s" } else { "" }));
                    said_park = true;
                }
                // A window that is about to free is worth waiting for. One already free is a retry now.
                let soon = chrono::Duration::seconds(5);
                wake = swarm.park_until().filter(|at| *at > Utc::now() + soon).map(|at| tokio::time::Instant::from_std(std::time::Instant::now() + (at - Utc::now()).to_std().unwrap_or_default()));
            }
        }
        tokio::select! {
            joined = swarm.tasks.join_next(), if !swarm.tasks.is_empty() => {
                if let Some(Ok((index, stage, summary))) = joined {
                    swarm.done(index, stage, summary).await;
                }
                said_park = false;
            }
            sent = swarm.commands.recv() => {
                if let Some(Command::Merge(index)) = sent {
                    swarm.bring_back(index).await;
                }
            }
            _ = token.cancelled() => {}
            _ = async { tokio::time::sleep_until(wake.unwrap()).await }, if wake.is_some() => {
                wake = None;
                said_park = false;
            }
        }
    }
    swarm.plan
}

/// The first contractor badge nobody in this shift has worn. The desk keeps C-001.
pub fn next_contractor(store: &ShiftStore) -> u32 {
    let worn = store
        .load()
        .iter()
        .filter_map(|event| match event {
            Event::AgentStarted { agent, .. } => Some(agent.0.strip_prefix("c-")?.parse::<u32>().ok()?),
            _ => None,
        })
        .chain(std::iter::once(1))
        .max()
        .unwrap_or(1);
    worn + 1
}

struct Swarm {
    labor: Arc<dyn Labor>,
    shop: Arc<AppCtx>,
    store: Arc<ShiftStore>,
    bus: Bus,
    plan: Plan,
    lines: Vec<Priced>,
    tasks: JoinSet<(usize, Stage, RunSummary)>,
    /// The stage each unit is running right now.
    slots: Vec<Option<Stage>>,
    parked: HashSet<usize>,
    checks: std::collections::HashMap<usize, Checked>,
    /// An accepted unit in auto mode, waiting for the loop to bring it back.
    pending_merge: Option<usize>,
    badge: u32,
    started: Instant,
    resume: bool,
    /// Cancelled to stop every run at once, the boss's token still standing.
    runs: CancellationToken,
    commands: mpsc::UnboundedReceiver<Command>,
}

impl Swarm {
    fn publish(&self) {
        if let Ok(json) = serde_json::to_value(&self.plan) {
            self.bus.publish(Event::WorkOrder { json });
        }
    }

    fn note(&self, text: impl Into<String>) {
        self.bus.publish(Event::Notice { text: text.into() });
    }

    fn line(&self, index: usize, stage: Stage) -> Option<Priced> {
        let id = &self.plan.order.units[index].id;
        self.lines.iter().find(|line| line.unit == *id && line.stage == stage).cloned()
    }

    /// What a unit does next, or None when every gate behind it has passed.
    fn next_stage(&self, index: usize) -> Option<Stage> {
        let unit = &self.plan.order.units[index];
        let passed = |stage| self.plan.progress[index].cleared.contains(&stage);
        if !passed(Stage::Work) {
            Some(Stage::Work)
        } else if !passed(Stage::Lead) {
            Some(Stage::Lead)
        } else if unit.polish && !passed(Stage::Polish) {
            Some(Stage::Polish)
        } else if unit.sensitive && !passed(Stage::Audit) {
            Some(Stage::Audit)
        } else {
            None
        }
    }

    /// A unit can start once everything it depends on is in the boss's tree.
    /// Accepted is not enough, because an accepted unit is not merged yet. Live,
    /// in the mode where the boss merges, two dependents started the moment
    /// their dependency was accepted and were cut from a tree without it.
    fn dependencies_done(&self, index: usize) -> bool {
        self.plan.order.units[index].depends_on.iter().all(|dep| self.plan.index(dep).is_some_and(|at| self.plan.progress[at].state == State::Merged))
    }

    /// Fill the free slots with whatever can start.
    async fn launch(&mut self) {
        let parallel = self.shop.tune().max_parallel.max(1);
        let mut free = parallel.saturating_sub(self.slots.iter().filter(|slot| **slot == Some(Stage::Work)).count());
        for index in 0..self.plan.order.units.len() {
            if self.slots[index].is_some() || self.parked.contains(&index) {
                continue;
            }
            let Some(stage) = self.next_stage(index) else { continue };
            let state = self.plan.progress[index].state;
            let allowed = match stage {
                Stage::Work => matches!(state, State::Pending | State::Reopened) && self.dependencies_done(index),
                _ => state == State::Review,
            };
            if !allowed || (stage == Stage::Work && free == 0) {
                continue;
            }
            if self.start(index, stage).await && stage == Stage::Work {
                free -= 1;
            }
        }
    }

    /// Start one run. False when it was parked instead.
    async fn start(&mut self, index: usize, stage: Stage) -> bool {
        let Some(line) = self.line(index, stage) else {
            self.plan.progress[index].state = State::Stopped;
            self.plan.progress[index].note = Some(format!("nothing was priced for its {}", stage.word()));
            self.publish();
            return false;
        };
        let unit = self.plan.order.units[index].clone();
        let (kind, size): (String, Size) = match stage {
            Stage::Work => (unit.kind.clone(), unit.size),
            Stage::Audit => (AUDIT.into(), Size::M),
            _ => (REVIEW.into(), Size::S),
        };
        let mut pick = line.pick.clone();
        let at = Utc::now();
        let (share, _) = room(&self.shop, &pick.model, at);
        let mut wait = decide(share, self.shop.router.headroom) == Room::Wait;
        if decide(share, self.shop.router.headroom) == Room::Move && self.shop.tune().failover {
            // The window is nearly full. Another provider takes it, but never
            // one that spends money the boss did not see on the card.
            let mut blocked = router::blocked(&self.shop).await;
            blocked.push(self.provider(&pick.model));
            for money in self.money_providers() {
                if !self.lines.iter().any(|priced| self.provider(&priced.pick.model) == money) {
                    blocked.push(money);
                }
            }
            if let Some(other) = router::pick(&self.shop, &kind, size, &blocked, None) {
                if other.model != pick.model {
                    self.note(format!("unit {} moves to {}. Its window was nearly full", unit.id, other.model));
                }
                wait = room(&self.shop, &other.model, at).0 >= 1.0;
                pick = other;
            }
        }
        if wait {
            self.parked.insert(index);
            self.publish();
            return false;
        }
        let made = match stage {
            Stage::Work => self.work_spec(index, &unit, &pick).await.map(|(spec, cut_from)| (spec, Some(cut_from))),
            _ => self.review_spec(&unit, stage, &line, &pick, self.cut_from(index)).await.map(|spec| (spec, None)),
        };
        let (mut spec, cut_from) = match made {
            Ok(made) => made,
            Err(why) => {
                self.plan.progress[index].state = State::Stopped;
                self.plan.progress[index].note = Some(why);
                self.publish();
                return false;
            }
        };
        spec.model = pick.model.clone();
        spec.effort = pick.effort.clone();
        let estimate = self.plan.estimate(&unit.id, &self.lines);
        let progress = &mut self.plan.progress[index];
        if cut_from.is_some() {
            progress.cut_from = cut_from;
        }
        if stage == Stage::Work {
            progress.attempts += 1;
            progress.contractor = Some(format!("c-{:03}", self.badge));
            self.badge += 1;
        }
        progress.model = Some(spec.model.clone());
        progress.effort = Some(spec.effort.clone());
        if progress.estimate.is_none() {
            progress.estimate = Some(estimate);
        }
        progress.state = if stage == Stage::Work { State::Running } else { State::Review };
        let labor = self.labor.clone();
        let token = self.runs.child_token();
        self.slots[index] = Some(stage);
        self.tasks.spawn(async move {
            let summary = labor.run(spec, token).await;
            (index, stage, summary)
        });
        self.publish();
        true
    }

    fn provider(&self, model: &str) -> String {
        self.shop.catalog.model(model).and_then(|m| self.shop.catalog.provider_of(m)).map(|p| p.id.clone()).unwrap_or_default()
    }

    fn money_providers(&self) -> Vec<String> {
        self.shop.catalog.providers.iter().filter(|p| p.billing == Billing::Usd).map(|p| p.id.clone()).collect()
    }

    /// The commit a unit's branch was cut from. A unit cut before this was
    /// written counts the boss's HEAD as its start.
    fn cut_from(&self, index: usize) -> &str {
        self.plan.progress[index].cut_from.as_deref().unwrap_or("")
    }

    fn unit_context(&self, unit: &Unit, path: &Path) -> Result<crate::memory::context::Materialized, String> {
        let skills = dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")).join(".agents/skills");
        crate::memory::context::materialize(&self.shop.shelf, &skills, &self.store, unit, path)
    }

    /// The card a contractor gets. Fresh context, its own worktree, nobody to ask.
    /// It comes with the commit the worktree was cut from, which the gates diff against.
    async fn work_spec(&self, index: usize, unit: &Unit, pick: &Pick) -> Result<(AgentSpec, String), String> {
        let progress = &self.plan.progress[index];
        let finding = (progress.state == State::Reopened).then(|| progress.note.clone()).flatten();
        let mut text = card(unit, &self.plan.order.goal, finding.as_deref());
        let fresh = progress.attempts == 0 && !self.resume;
        // A unit starts from the tree as it stands, with everything that merged before it in it.
        let cut_from = match progress.cut_from.clone() {
            Some(commit) => commit,
            None if fresh => current(&self.shop.root).await?,
            None => git(&self.shop.root, &["rev-parse", "HEAD"]).await?.trim().to_string(),
        };
        let path = cut(&self.shop.root, &unit.id, &cut_from, fresh).await?;
        text.push_str(&format!(
            "\nYour working tree is {} on branch {}. Work only there, through the tools. The harness commits. Never commit, never push, never switch branches.\n",
            path.display(),
            branch(&unit.id)
        ));
        let loaded = self.unit_context(unit, &path)?;
        text.push_str(&loaded.prompt);
        let badge = format!("c-{:03}", self.badge);
        let mut spec = if unit.context.is_empty() {
            agent::spec_for(&self.shop, &text, Some(&badge), pick.model.clone(), pick.effort.clone(), unit.persona, None, Vec::new())
        } else {
            agent::spec_for_fresh(&self.shop, &text, Some(&badge), pick.model.clone(), pick.effort.clone(), unit.persona, None, loaded.pieces)
        }.map_err(|e| format!("{e:#}"))?;
        spec.tools.retain(|tool| LEAN.contains(&tool.spec().name.as_str()));
        spec.scope = unit.files.iter().map(|file| path.join(file.trim_start_matches("./"))).collect();
        spec.home = path;
        spec.shown = Some(format!("unit {}: {}", unit.id, unit.title));
        spec.caps.max_turns = self.shop.cfg.agent.max_turns.max(1);
        spec.caps.max_charge = Some(scaled(self.plan.estimate(&unit.id, &self.lines), self.shop.cfg.agent.overrun_ratio));
        Ok((spec, cut_from))
    }

    /// A gate. Fresh context, the diff, no write tools, nobody to ask.
    #[allow(clippy::too_many_arguments)]
    async fn review_spec(&self, unit: &Unit, stage: Stage, line: &Priced, pick: &Pick, cut_from: &str) -> Result<AgentSpec, String> {
        let path = worktree(&self.shop.root, &unit.id);
        let patch = match cut_from {
            "" => String::new(),
            _ => patch(&path, cut_from).await,
        };
        let persona = if stage == Stage::Lead { self.shop.router.kind(REVIEW).map_or(0.0, |k| k.persona) } else { 0.8 };
        let loaded = self.unit_context(unit, &path)?;
        let mut text = review_prompt(stage, unit, &self.plan.order.goal, &path, &patch);
        text.push_str(&loaded.prompt);
        let mut spec = if unit.context.is_empty() {
            agent::spec_for(&self.shop, &text, Some(&line.who), pick.model.clone(), pick.effort.clone(), persona, Some(REVIEW_TURNS), Vec::new())
        } else {
            agent::spec_for_fresh(&self.shop, &text, Some(&line.who), pick.model.clone(), pick.effort.clone(), persona, Some(REVIEW_TURNS), loaded.pieces)
        }.map_err(|e| format!("{e:#}"))?;
        spec.home = path;
        spec.readonly = true;
        spec.shown = Some(format!("{} of unit {}: {}", stage.word(), unit.id, unit.title));
        spec.caps.max_turns = REVIEW_TURNS;
        Ok(spec)
    }

    /// Every run still going comes home.
    async fn drain(&mut self) {
        while let Some(joined) = self.tasks.join_next().await {
            if let Ok((index, stage, summary)) = joined {
                self.done(index, stage, summary).await;
            }
        }
    }

    /// A run ended. The check decides, then the gates, then the merge.
    async fn done(&mut self, index: usize, stage: Stage, summary: RunSummary) {
        self.slots[index] = None;
        let unit = self.plan.order.units[index].clone();
        let stopped = self.runs.is_cancelled();
        let ratio = self.shop.cfg.agent.overrun_ratio;
        {
            let progress = &mut self.plan.progress[index];
            for flag in &summary.flags {
                if !progress.flags.contains(flag) {
                    progress.flags.push(flag.clone());
                }
            }
        }
        if stopped {
            self.plan.progress[index].state = State::Stopped;
            self.plan.progress[index].note = Some("stopped by the boss".into());
            self.publish();
            return;
        }
        // A unit that outran its estimate stops there. The rest of the order keeps its budget.
        if let Some(estimate) = self.plan.progress[index].estimate {
            let spent = self.plan.progress[index].spent;
            if (estimate.credits > 0.0 && spent.credits > estimate.credits * ratio) || (estimate.usd > 0.0 && spent.usd > estimate.usd * ratio) {
                self.plan.progress[index].state = State::Stopped;
                self.plan.progress[index].note = Some(format!("overran its estimate, {spent} against {estimate}"));
                self.publish();
                return;
            }
        }
        {
            let progress = &mut self.plan.progress[index];
            progress.spent += summary.charge;
            progress.turns += summary.turns;
            progress.usage += summary.usage;
        }
        let accepted = verdict(&summary.reply) == Some(true);
        match stage {
            Stage::Work => self.work_done(index, &unit).await,
            _ => self.gate_done(index, stage, &unit, &summary),
        }
        if self.plan.progress[index].state == State::Accepted {
            if let Err(why) = self.write_result(index, &unit).await {
                self.plan.progress[index].state = State::Stopped;
                self.plan.progress[index].note = Some(format!("the unit passed but its result manifest could not be written. {why}"));
            }
        }
        // The ledger gets one line per run, with what it decided.
        if let Some(line) = self.line(index, stage) {
            self.shop.results.append(&Outcome {
                ts: now(),
                shift: self.store.id.clone(),
                unit: format!("{}#{}", unit.id, stage.word()),
                kind: line.pick_kind(&unit),
                model: line.pick.model.clone(),
                effort: line.pick.effort.clone(),
                usage: summary.usage,
                charge: summary.charge,
                persona: unit.persona,
                check_kind: if unit.check.is_judge() { "judged" } else { "command" }.into(),
                attempt: self.plan.progress[index].attempts as u32,
                passed: match stage {
                    Stage::Work => self.plan.progress[index].cleared.contains(&Stage::Work),
                    _ => accepted,
                },
            });
        }
        self.publish();
    }

    async fn write_result(&self, index: usize, unit: &Unit) -> Result<(), String> {
        use crate::memory::context::{bounded_strings, CheckResult, UnitResult};

        let path = worktree(&self.shop.root, &unit.id);
        let cut_from = self.cut_from(index);
        let changed = if cut_from.is_empty() { String::new() } else { git(&path, &["diff", "--name-only", cut_from]).await? };
        let changed_files = changed.lines().map(str::to_string).collect::<Vec<_>>();
        let checked = self.checks.get(&index);
        let result = UnitResult {
            version: 1,
            unit: unit.id.clone(),
            outcome: unit.outcome.clone(),
            checks: vec![CheckResult {
                command: unit.check.text(),
                passed: true,
                output: checked.map(|check| check.output.chars().take(2_000).collect()).unwrap_or_else(|| "Accepted after every required review stage.".into()),
            }],
            changed_files: bounded_strings(&changed_files),
            artifacts: bounded_strings(&unit.files),
            handoff: format!("{}. Required checks and review stages passed.", unit.outcome),
        };
        crate::memory::context::write_result(&self.store, &result)?;
        Ok(())
    }

    /// The contractor is done. The harness runs the check.
    async fn work_done(&mut self, index: usize, unit: &Unit) {
        let path = worktree(&self.shop.root, &unit.id);
        if let Check::Command { argv, cwd } = &unit.check {
            let timeout = Duration::from_secs(self.shop.cfg.shell.max_timeout_secs.max(5));
            let checked = check(&path, cwd, argv, timeout).await;
            if !checked.ok {
                let attempts = self.plan.progress[index].attempts;
                let (state, lead) = if attempts < MAX_ATTEMPTS { (State::Reopened, "The check failed") } else { (State::Failed, "The check failed on every attempt") };
                self.plan.progress[index].state = state;
                self.plan.progress[index].note = Some(format!("{lead}. Exit was not 0.\n{}", checked.output));
                self.note(format!("unit {} failed its check{}", unit.id, if state == State::Failed { ", and it is out of attempts" } else { "" }));
                return;
            }
            self.checks.insert(index, checked);
        }
        // A judged check is the lead's to make. A command passed. Either way the work is committed on its branch.
        match commit(&path, &unit.files, &format!("unit {}: {}", unit.id, unit.title), &self.shop.root).await {
            Ok(_) => {}
            Err(why) => {
                self.plan.progress[index].state = State::Stopped;
                self.plan.progress[index].note = Some(format!("the harness could not commit in the worktree. {why}"));
                return;
            }
        }
        self.plan.progress[index].cleared.push(Stage::Work);
        self.plan.progress[index].state = State::Review;
    }

    /// A gate came back. Accept moves the unit on. Reopen sends it back with the finding.
    fn gate_done(&mut self, index: usize, stage: Stage, unit: &Unit, summary: &RunSummary) {
        let reviewer = match stage {
            Stage::Lead => unit.lead.clone(),
            Stage::Polish => "Peter".into(),
            _ => "Vex".into(),
        };
        match verdict(&summary.reply) {
            Some(true) => {
                self.plan.progress[index].cleared.push(stage);
                self.plan.progress[index].note = None;
                let more = self.next_stage(index).is_some();
                self.plan.progress[index].state = if more { State::Review } else { State::Accepted };
                if !more {
                    self.note(format!("unit {} is accepted", unit.id));
                    if self.plan.order.merge == Merge::Auto {
                        // Brought back when the loop comes round, never inside a borrow.
                        self.pending_merge = Some(index);
                    }
                }
            }
            verdict => {
                let said = match verdict {
                    Some(false) => format!("{reviewer} reopened it."),
                    _ => format!("{reviewer} read it and gave no verdict line."),
                };
                let finding = findings(&summary.reply);
                let attempts = self.plan.progress[index].attempts;
                let again = attempts < MAX_ATTEMPTS;
                let (state, lead) = if again { (State::Reopened, said.clone()) } else { (State::Failed, format!("{said} It is out of attempts.")) };
                self.plan.progress[index].state = state;
                // The work runs again, the check runs again, and every gate reads it again.
                self.plan.progress[index].cleared.clear();
                self.plan.progress[index].note = Some(format!("{lead}\n{finding}"));
                self.note(format!("unit {} {} back", unit.id, if again { "goes" } else { "failed and comes" }));
            }
        }
    }

    /// The first moment a parked unit could start.
    fn park_until(&self) -> Option<DateTime<Utc>> {
        let at = Utc::now();
        self.parked.iter().filter_map(|index| self.next_stage(*index).and_then(|stage| self.line(*index, stage)).and_then(|line| room(&self.shop, &line.pick.model, at).1)).min()
    }

    /// Bring an accepted unit back into the boss's tree, in dependency order.
    async fn bring_back(&mut self, index: usize) {
        if self.plan.progress[index].state == State::Merged {
            return;
        }
        let outcome = merge_unit(&self.shop, &mut self.plan, index).await;
        match outcome {
            Ok(true) => {
                self.note(format!("unit {} is back in your tree", self.plan.order.units[index].id));
            }
            Ok(false) => {}
            Err(why) => {
                self.plan.progress[index].state = State::Stopped;
                self.plan.progress[index].note = Some(why);
            }
        }
        self.publish();
    }

    fn halt(&mut self, why: &str) {
        for progress in &mut self.plan.progress {
            if matches!(progress.state, State::Running | State::Review | State::Reopened) {
                progress.state = State::Stopped;
                progress.note = Some(why.to_string());
            }
        }
        self.finish(Status::Stopped);
    }

    /// Nothing is left that could move on its own.
    fn finish(&mut self, status: Status) {
        // What each waiting unit is stuck behind, read before anything is written.
        let stuck: Vec<Option<Vec<String>>> = self
            .plan
            .progress
            .iter()
            .enumerate()
            .map(|(index, progress)| {
                (progress.state == State::Pending).then(|| {
                    self.plan.order.units[index]
                        .depends_on
                        .iter()
                        .filter(|dep| self.plan.index(dep).is_some_and(|at| !matches!(self.plan.progress[at].state, State::Accepted | State::Merged)))
                        .cloned()
                        .collect()
                })
            })
            .collect();
        for (progress, waits) in self.plan.progress.iter_mut().zip(stuck) {
            if let Some(waits) = waits {
                let note = if waits.is_empty() { "nothing was left for it to do".to_string() } else { format!("it waited on {}, which did not finish", waits.join(", ")) };
                progress.state = State::Skipped;
                progress.note = Some(note);
            }
        }
        self.plan.status = status;
        self.plan.report = Some(report(&self.plan, self.started.elapsed()));
        self.publish();
    }
}

fn scaled(charge: Charge, ratio: f64) -> Charge {
    Charge { credits: charge.credits * ratio, usd: charge.usd * ratio }
}

impl Priced {
    /// The router kind a line was priced as.
    fn pick_kind(&self, unit: &Unit) -> String {
        match self.stage {
            Stage::Work => unit.kind.clone(),
            Stage::Audit => AUDIT.into(),
            _ => REVIEW.into(),
        }
    }
}

/// Bring one accepted unit back. True when it landed, false when it went back
/// for another attempt, and Err when only the boss can sort it out.
///
/// The boss's latest tree goes under the unit first, so what comes back is the
/// unit's own change and nothing else. A clean tree gets a real merge and a
/// commit. A dirty one gets the change applied to the working tree, and the
/// committing stays with the boss.
pub async fn merge_unit(shop: &AppCtx, plan: &mut Plan, index: usize) -> Result<bool, String> {
    // Already back. A second ask is a nod, not a failure. Live, one turned a
    // merged unit into a stopped one.
    if matches!(plan.progress[index].state, State::Merged) {
        return Ok(true);
    }
    let id = plan.order.units[index].id.clone();
    let root = &shop.root;
    let path = worktree(root, &id);
    if !path.exists() {
        return Err("its worktree is gone. Nothing to bring back".into());
    }
    let cur = current(root).await?;
    // The boss's tree moved since the branch was cut. It goes under the unit
    // first, and a conflict lands in the contractor's worktree, where the
    // contractor resolves it.
    let fork = git(&path, &["merge-base", &cur, "HEAD"]).await?.trim().to_string();
    let moved = git(&path, &["diff", "--quiet", &fork, &cur]).await.is_err();
    if moved {
        if let Err(_) = git(&path, &["-c", "rerere.enabled=false", "merge", "--no-edit", &cur]).await {
            let files = conflicts(&path).await;
            let note = format!(
                "Your tree moved under this unit and conflicted in {}. Resolve each one in your working tree, keep both sides' intent, and run the check again.",
                if files.is_empty() { "its files".to_string() } else { files.join(", ") }
            );
            return reopen(plan, index, &id, &note);
        }
    }
    let dirty = !git(root, &["status", "--porcelain"]).await.unwrap_or_default().trim().is_empty();
    if dirty {
        let tip = git(&path, &["rev-parse", "HEAD"]).await?.trim().to_string();
        let diff = git(&path, &["diff", "--binary", &cur, &tip]).await?;
        if !diff.trim().is_empty() {
            if let Err(why) = git_with(root, &["apply", "--check", "--whitespace=nowarn"], Some(&diff)).await {
                return reopen(plan, index, &id, &format!("The change no longer applies to the boss's working tree. {why}"));
            }
            git_with(root, &["apply", "--whitespace=nowarn"], Some(&diff)).await?;
        }
        let _ = git(root, &["worktree", "remove", "--force", &path.display().to_string()]).await;
        plan.progress[index].state = State::Merged;
        plan.progress[index].note = Some("applied to your working tree. Your tree has uncommitted work, so nothing was committed for you".into());
        return Ok(true);
    }
    // A clean tree gets a real merge, made the way the boss makes his own.
    let who = identity(root).await;
    if let Err(why) = git(root, &["-c", &who[1], "-c", &who[3], "merge", "--no-ff", "--no-edit", &branch(&id)]).await {
        let _ = git(root, &["merge", "--abort"]).await;
        return reopen(plan, index, &id, &format!("The merge into your tree conflicted. {why}"));
    }
    let _ = git(root, &["worktree", "remove", "--force", &path.display().to_string()]).await;
    plan.progress[index].state = State::Merged;
    plan.progress[index].note = Some("merged".into());
    Ok(true)
}

/// A conflict sends the unit back, as long as it has an attempt left.
fn reopen(plan: &mut Plan, index: usize, id: &str, note: &str) -> Result<bool, String> {
    let again = plan.progress[index].attempts < MAX_ATTEMPTS;
    plan.progress[index].state = if again { State::Reopened } else { State::Failed };
    plan.progress[index].note = Some(note.to_string());
    if !again {
        return Err(format!("unit {id} could not come back and it is out of attempts. {note}"));
    }
    Ok(false)
}

/// The report a finished order ships with. A unit by unit map, the spend against
/// the estimate, and why each one stands where it does.
pub fn report(plan: &Plan, elapsed: Duration) -> String {
    let mut out = format!("{}\n\n", plan.order.goal);
    for (unit, progress) in plan.order.units.iter().zip(&plan.progress) {
        out.push_str(&format!("{:<14} {}  {}", progress.state.word(), unit.id, unit.title));
        match progress.estimate {
            Some(estimate) if !estimate.is_zero() || !progress.spent.is_zero() => out.push_str(&format!("   {} of {}", progress.spent, estimate)),
            _ => {}
        }
        out.push('\n');
        if let Some(note) = &progress.note {
            for line in note.lines().take(3) {
                out.push_str(&format!("    {line}\n"));
            }
        }
    }
    let minutes = elapsed.as_secs() / 60;
    out.push_str(&format!("\nSpent {} against an estimate of {}. {} model turns. {} minutes.\n", plan.spent(), plan.estimated, plan.turns(), minutes));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Usage;

    /// A unit whose check is that its own file exists.
    fn unit(id: &str, deps: &[&str]) -> Unit {
        Unit {
            id: id.into(),
            title: format!("Write {id}.txt"),
            outcome: format!("{id}.txt exists"),
            check: Check::Command { argv: vec!["test".into(), "-f".into(), format!("{id}.txt")], cwd: ".".into() },
            files: vec![format!("{id}.txt")],
            depends_on: deps.iter().map(|d| d.to_string()).collect(),
            kind: "code_small".into(),
            size: Size::S,
            persona: 0.0,
            lead: "chuma".into(),
            polish: false,
            sensitive: false,
            context: Default::default(),
        }
    }

    fn order(units: Vec<Unit>, merge: Merge, credits: f64) -> Plan {
        let order = crate::workorder::WorkOrder { goal: "A scratch job".into(), units, ceiling: crate::workorder::Ceiling { credits, usd: 0.0, turns: 0, minutes: 0 }, merge, risks: vec![] };
        Plan::new(order, Status::Approved)
    }

    fn lines(units: &[Unit]) -> Vec<Priced> {
        units
            .iter()
            .flat_map(|unit| {
                [Stage::Work, Stage::Lead].map(|stage| Priced {
                    unit: unit.id.clone(),
                    stage,
                    who: if stage == Stage::Lead { "chuma".into() } else { String::new() },
                    pick: Pick { model: "glm-5.4".into(), effort: "high".into(), pass: 0.9, usage: Usage::default(), charge: Charge::credits(1.0), flags: vec![] },
                })
            })
            .collect()
    }


    /// A contractor who does what the card says, and a lead who accepts.
    struct Fake {
        /// Units whose check never passes.
        never: Vec<String>,
        /// What each run is charged.
        credits: f64,
        runs: std::sync::atomic::AtomicUsize,
        verdict: String,
    }

    impl Fake {
        fn new() -> Fake {
            Fake { never: Vec::new(), credits: 1.0, runs: Default::default(), verdict: "Looks right.\nVERDICT: accept".into() }
        }
    }

    impl Labor for Fake {
        fn run(&self, spec: AgentSpec, _token: CancellationToken) -> BoxFuture<'_, RunSummary> {
            Box::pin(async move {
                self.runs.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let (id, work) = match spec.shown.as_deref() {
                    Some(shown) if shown.starts_with("unit ") => (shown[5..].split(':').next().unwrap_or("").to_string(), true),
                    Some(shown) => (shown.split("unit ").nth(1).unwrap_or("").split(':').next().unwrap_or("").to_string(), false),
                    None => (String::new(), false),
                };
                if work {
                    let names: Vec<String> = spec.tools.iter().map(|tool| tool.spec().name.clone()).collect();
                    assert!(names.iter().all(|name| LEAN.contains(&name.as_str())), "a contractor carries the lean set. {names:?}");
                    for wanted in ["read", "write", "bash", "question", "jev"] {
                        assert!(names.iter().any(|name| name == wanted), "a contractor can read, write, and run. {names:?}");
                    }
                    assert!(spec.scope.iter().all(|dir| dir.starts_with(&spec.home)), "a contractor may write only in its own worktree. {:?}", spec.scope);
                    assert!(spec.home.ends_with(&id), "the worktree is the unit's. {}", spec.home.display());
                    if !self.never.contains(&id) {
                        std::fs::write(spec.home.join(format!("{id}.txt")), format!("from {id}")).unwrap();
                    }
                    assert!(matches!(check(&spec.home, ".", &["test".into(), "-f".into(), format!("{id}.txt")], Duration::from_secs(5)).await, Checked { ok: true, .. }) == !self.never.contains(&id));
                    RunSummary { turns: 2, charge: Charge::credits(self.credits), usage: Usage { input: 10, cached: 0, output: 5, estimated: false }, reason: "done".into(), flags: vec![], ..Default::default() }
                } else {
                    assert!(spec.readonly, "a reviewer never writes");
                    assert!(spec.agent.0 == "chuma", "the lead runs the gate. {}", spec.agent.0);
                    RunSummary { turns: 1, charge: Charge::credits(self.credits), usage: Usage { input: 10, cached: 0, output: 5, estimated: false }, reason: "done".into(), reply: self.verdict.clone(), ..Default::default() }
                }
            })
        }
    }

    /// A git repo with one commit, and a Shop pointed at scratch data.
    async fn scratch() -> (tempfile::TempDir, Arc<AppCtx>, Arc<ShiftStore>, Bus) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("readme.txt"), "scratch\n").unwrap();
        git(&root, &["init", "-q", "-b", "main"]).await.unwrap();
        git(&root, &["add", "."]).await.unwrap();
        git(&root, &["-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "-q", "-m", "first"]).await.unwrap();

        let paths = crate::config::Paths { data_dir: dir.path().join("data"), ..crate::config::Paths::detect() };
        let mut shop = AppCtx::load(root).unwrap();
        shop.paths = paths.clone();
        shop.ledger = crate::budget::UsageLedger::open(&paths).unwrap();
        shop.results = crate::budget::ResultsLedger::open(&paths).unwrap();
        let store = Arc::new(ShiftStore::create(&paths.data_dir, &shop.cwd).unwrap());
        let bus = Bus::new();
        (dir, Arc::new(shop), store, bus)
    }

    async fn run_to_end(shop: Arc<AppCtx>, store: Arc<ShiftStore>, bus: Bus, plan: Plan, lines: Vec<Priced>, fake: Fake) -> Plan {
        // The same setup start does. It keeps the Shop's worktrees out of a status.
        base(&shop.root).await.unwrap();
        let (_tx, rx) = mpsc::unbounded_channel();
        drive(Arc::new(fake), shop, store, bus, plan, lines, CancellationToken::new(), rx).await
    }

    #[tokio::test]
    async fn a_swarm_runs_two_units_in_order_and_merges_them() {
        let (_dir, shop, store, bus) = scratch().await;
        let units = vec![unit("a", &[]), unit("b", &["a"])];
        let fake = Fake::new();
        let plan = run_to_end(shop.clone(), store.clone(), bus.clone(), order(units.clone(), Merge::Auto, 1_000.0), lines(&units), fake).await;
        assert_eq!(plan.status, Status::Done, "an order that ran out of work is done");
        let states: Vec<State> = plan.progress.iter().map(|p| p.state).collect();
        assert_eq!(states, vec![State::Merged, State::Merged], "{:?}", plan.progress);
        assert!(std::fs::read_to_string(shop.root.join("a.txt")).unwrap().contains("from a"));
        assert!(std::fs::read_to_string(shop.root.join("b.txt")).unwrap().contains("from b"));
        assert!(!worktree(&shop.root, "a").exists() && !worktree(&shop.root, "b").exists(), "a merged worktree is cleaned up");
        let log = git(&shop.root, &["log", "--oneline"]).await.unwrap();
        assert!(log.contains("unit a:") && log.contains("unit b:"), "each verified unit is a commit. {log}");
        assert!(git(&shop.root, &["status", "--porcelain"]).await.unwrap().trim().is_empty(), "the boss's tree is clean after a clean merge");
        assert_eq!(plan.spent(), Charge::credits(4.0), "two runs on each unit, work and lead. {:?}", plan.spent());
        assert_eq!(plan.progress[1].attempts, 1);
        assert_eq!((plan.progress[0].contractor.as_deref(), plan.progress[1].contractor.as_deref()), (Some("c-002"), Some("c-003")), "the desk keeps C-001, and every attempt is a fresh contractor");
        assert!(plan.report.as_deref().unwrap().contains("merged") && plan.report.as_deref().unwrap().contains("a  Write a"), "{}", plan.report.as_deref().unwrap_or_default());
        let outcomes = shop.results.all();
        assert_eq!(outcomes.len(), 4, "every run lands in the results ledger. {:?}", outcomes.iter().map(|o| o.unit.clone()).collect::<Vec<_>>());
        assert!(outcomes.iter().all(|o| o.passed), "a clean unit passes first try");
    }

    #[tokio::test]
    async fn a_unit_starts_from_the_tree_with_its_dependency_already_in_it() {
        let (_dir, shop, store, bus) = scratch().await;
        // A check that can only pass where the dependency's file already is.
        let mut b = unit("b", &["a"]);
        b.check = Check::Command { argv: vec!["test".into(), "-f".into(), "a.txt".into(), "-a".into(), "-f".into(), "b.txt".into()], cwd: ".".into() };
        let units = vec![unit("a", &[]), b];
        let plan = run_to_end(shop.clone(), store, bus, order(units.clone(), Merge::Auto, 1_000.0), lines(&units), Fake::new()).await;
        assert_eq!(plan.progress[1].state, State::Merged, "{:?}", plan.progress[1]);
        assert_eq!(plan.progress[1].attempts, 1, "it passed the first time. {:?}", plan.progress[1].note);
        let (first, second) = (plan.progress[0].cut_from.as_deref().unwrap(), plan.progress[1].cut_from.as_deref().unwrap());
        assert_ne!(first, second, "each unit is cut when it starts, not once for the whole order");
        // Live, the second unit could not find the first one's work and burned its turns looking.
        assert!(git(&shop.root, &["cat-file", "-e", &format!("{second}:a.txt")]).await.is_ok(), "the dependency's file is in the commit b was cut from");
    }

    #[tokio::test]
    async fn a_unit_that_keeps_failing_runs_out_of_attempts_and_its_dependent_is_skipped() {
        let (_dir, shop, store, bus) = scratch().await;
        let units = vec![unit("loop", &[]), unit("after", &["loop"])];
        let fake = Fake { never: vec!["loop".into()], ..Fake::new() };
        let plan = run_to_end(shop.clone(), store, bus, order(units.clone(), Merge::Auto, 1_000.0), lines(&units), fake).await;
        assert_eq!(plan.progress[0].state, State::Failed);
        assert_eq!(plan.progress[0].attempts, MAX_ATTEMPTS, "{:?}", plan.progress[0]);
        assert!(plan.progress[0].note.as_deref().unwrap().contains("on every attempt"), "{:?}", plan.progress[0].note);
        assert_eq!(plan.progress[1].state, State::Skipped);
        assert!(plan.progress[1].note.as_deref().unwrap().contains("waited on loop"), "{:?}", plan.progress[1].note);
        assert_eq!(plan.spent(), Charge::credits(2.0), "the lead never saw it, so nothing was spent on a gate. {:?}", plan.spent());
        assert!(!std::fs::read_to_string(shop.root.join("readme.txt")).unwrap().is_empty() && !shop.root.join("after.txt").exists());
    }

    #[tokio::test]
    async fn a_reopened_unit_goes_again_with_the_finding_on_its_card() {
        let (_dir, shop, store, bus) = scratch().await;
        let units = vec![unit("r", &[])];
        let fake = Fake { verdict: "The file has no newline.\nVERDICT: reopen".into(), ..Fake::new() };
        let plan = run_to_end(shop.clone(), store, bus, order(units.clone(), Merge::Auto, 1_000.0), lines(&units), fake).await;
        assert_eq!(plan.progress[0].state, State::Failed, "twice reopened is out of attempts. {:?}", plan.progress[0]);
        assert_eq!(plan.progress[0].attempts, MAX_ATTEMPTS);
        assert!(plan.progress[0].note.as_deref().unwrap().contains("chuma reopened it") && plan.progress[0].note.as_deref().unwrap().contains("no newline"), "{:?}", plan.progress[0].note);
        assert!(!shop.root.join("r.txt").exists(), "nothing unaccepted ever reaches the boss");
    }

    #[tokio::test]
    async fn a_ceiling_stops_the_order_where_it_stands() {
        let (_dir, shop, store, bus) = scratch().await;
        let units = vec![unit("x", &[]), unit("y", &[])];
        // 60 credits a run against a ceiling of 100. The first gate ends it.
        let fake = Fake { credits: 60.0, ..Fake::new() };
        let plan = run_to_end(shop.clone(), store, bus, order(units.clone(), Merge::Auto, 100.0), lines(&units), fake).await;
        assert_eq!(plan.status, Status::Stopped);
        assert!(plan.spent().credits <= 100.0 + 120.0, "nothing starts once the ceiling is past. {:?}", plan.spent());
        assert!(plan.report.as_deref().unwrap().contains("credit ceiling"), "{}", plan.report.as_deref().unwrap_or_default());
    }

    /// An order that waits for the boss, merged the way the desk does it, each
    /// unit as soon as it is accepted.
    async fn run_asked(shop: Arc<AppCtx>, store: Arc<ShiftStore>, bus: Bus, plan: Plan, lines: Vec<Priced>, fake: Fake) -> Plan {
        base(&shop.root).await.unwrap();
        let mut events = bus.subscribe();
        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(drive(Arc::new(fake), shop, store, bus, plan, lines, CancellationToken::new(), rx));
        let mut asked = std::collections::HashSet::new();
        while !task.is_finished() {
            // A handle is awaited once, at the end. Until then it is only asked if it is over.
            let got = tokio::time::timeout(Duration::from_millis(50), events.recv()).await;
            if let Ok(Ok(event)) = got {
                if let Event::WorkOrder { json } = event.as_ref() {
                    if let Ok(plan) = serde_json::from_value::<Plan>(json.clone()) {
                        for index in plan.mergeable() {
                            if asked.insert(index) {
                                let _ = tx.send(Command::Merge(index));
                            }
                        }
                    }
                }
            }
        }
        task.await.unwrap()
    }

    #[tokio::test]
    async fn a_dependent_waits_until_its_dependency_is_in_the_tree() {
        let (_dir, shop, store, bus) = scratch().await;
        let mut b = unit("b", &["a"]);
        b.check = Check::Command { argv: vec!["test".into(), "-f".into(), "a.txt".into(), "-a".into(), "-f".into(), "b.txt".into()], cwd: ".".into() };
        let units = vec![unit("a", &[]), b];
        let plan = run_asked(shop.clone(), store, bus, order(units.clone(), Merge::Ask, 1_000.0), lines(&units), Fake::new()).await;
        assert_eq!(plan.progress[1].state, State::Merged, "{:?}", plan.progress);
        assert_eq!(plan.progress[1].attempts, 1, "it passed the first time. {:?}", plan.progress[1].note);
        let second = plan.progress[1].cut_from.as_deref().unwrap();
        assert!(git(&shop.root, &["cat-file", "-e", &format!("{second}:a.txt")]).await.is_ok(), "the dependency's file is in the commit b was cut from");
    }

    #[tokio::test]
    async fn a_unit_that_changes_nothing_still_passes_its_gate_and_merges() {
        let (_dir, shop, store, bus) = scratch().await;
        // A check on work that is already there, so there is nothing to commit.
        let mut v = unit("verify", &[]);
        v.files = vec![];
        v.check = Check::Command { argv: vec!["test".into(), "-f".into(), "readme.txt".into()], cwd: ".".into() };
        let units = vec![v];
        let fake = Fake { never: vec!["verify".into()], ..Fake::new() };
        let plan = run_to_end(shop.clone(), store, bus, order(units.clone(), Merge::Auto, 1_000.0), lines(&units), fake).await;
        assert_eq!(plan.progress[0].state, State::Merged, "{:?}", plan.progress[0]);
        assert_eq!(plan.spent(), Charge::credits(2.0), "the lead read it, and no commit was made for nothing. {:?}", plan.spent());
        let log = git(&shop.root, &["log", "--oneline"]).await.unwrap();
        assert!(!log.contains("unit verify:"), "it changed nothing, so nothing was committed for it. {log}");
        assert!(git(&shop.root, &["status", "--porcelain"]).await.unwrap().trim().is_empty(), "and the boss's tree is as it was");
    }

    #[tokio::test]
    async fn a_unit_that_is_already_back_stays_back_when_asked_again() {
        let (_dir, shop, store, bus) = scratch().await;
        let units = vec![unit("a", &[]), unit("b", &["a"])];
        let mut plan = run_to_end(shop.clone(), store, bus, order(units.clone(), Merge::Auto, 1_000.0), lines(&units), Fake::new()).await;
        for index in [0, 1, 1, 0] {
            assert_eq!(merge_unit(&shop, &mut plan, index).await, Ok(true), "asking twice is a nod. {:?}", plan.progress[index]);
            assert_eq!(plan.progress[index].state, State::Merged);
            assert_eq!(plan.progress[index].note.as_deref(), Some("merged"));
        }
    }

    #[tokio::test]
    async fn a_dirty_tree_gets_the_change_applied_and_nothing_committed() {
        let (_dir, shop, store, bus) = scratch().await;
        // The boss has work of his own in the tree.
        std::fs::write(shop.root.join("readme.txt"), "scratch, half edited by the boss\n").unwrap();
        let units = vec![unit("d", &[])];
        let fake = Fake::new();
        let plan = run_to_end(shop.clone(), store, bus, order(units.clone(), Merge::Auto, 1_000.0), lines(&units), fake).await;
        assert_eq!(plan.progress[0].state, State::Merged, "{:?}", plan.progress[0]);
        assert!(plan.progress[0].note.as_deref().unwrap().contains("nothing was committed for you"), "{:?}", plan.progress[0].note);
        assert_eq!(std::fs::read_to_string(shop.root.join("readme.txt")).unwrap(), "scratch, half edited by the boss\n", "his own work is never committed and never lost");
        assert!(shop.root.join("d.txt").exists(), "the unit's change is in his tree");
        let status = git(&shop.root, &["status", "--porcelain"]).await.unwrap();
        assert!(status.contains("?? d.txt") && status.contains(" M readme.txt"), "{status}");
    }

    #[test]
    fn a_verdict_is_read_from_the_last_marked_line_and_nothing_else() {
        assert_eq!(verdict("Fine.\nVERDICT: accept"), Some(true));
        assert_eq!(verdict("A: 1\nverdict: Reopen it"), Some(false));
        assert_eq!(verdict("VERDICT: accept\nVERDICT: reopen"), Some(false), "the last word is the verdict");
        assert_eq!(verdict("I think it is fine."), None);
        assert_eq!(verdict("VERDICT: maybe"), None);
        assert_eq!(findings("Step one.\nIt broke.\nVERDICT: reopen"), "Step one.\nIt broke.");
    }

    #[test]
    fn ceilings_and_windows_decide_by_rule() {
        let units = vec![unit("a", &[])];
        let mut plan = order(units.clone(), Merge::Ask, 10.0);
        plan.order.ceiling.turns = 3;
        plan.order.ceiling.minutes = 5;
        plan.progress[0].spent = Charge::credits(9.0);
        assert_eq!(breach(&plan, Duration::from_secs(60)), None);
        plan.progress[0].spent = Charge::credits(11.0);
        assert_eq!(breach(&plan, Duration::from_secs(60)), Some(Breach::Credits(11.0)));
        plan.progress[0].spent = Charge::credits(1.0);
        plan.progress[0].turns = 4;
        assert_eq!(breach(&plan, Duration::from_secs(60)), Some(Breach::Turns(4)));
        plan.progress[0].turns = 0;
        assert_eq!(breach(&plan, Duration::from_secs(6 * 60)), Some(Breach::Minutes(6)));
        assert!(breach(&plan, Duration::from_secs(5 * 60)).is_none(), "five minutes is inside a five minute ceiling");

        assert_eq!(decide(0.5, 0.9), Room::Go);
        assert_eq!(decide(0.9, 0.9), Room::Move);
        assert_eq!(decide(1.0, 0.9), Room::Wait);
        assert_eq!(cap("abc", 10), "abc");
        assert!(cap(&"x".repeat(20), 10).contains("cut here"));
        assert_eq!(tail("a\nbc"), "a\nbc");
    }

    #[tokio::test]
    async fn a_check_is_a_command_and_its_exit_code_is_the_answer() {
        assert!(check(Path::new("/"), ".", &["true".into()], Duration::from_secs(5)).await.ok);
        let failed = check(Path::new("/"), ".", &["sh".into(), "-c".into(), "echo nope >&2; exit 3".into()], Duration::from_secs(5)).await;
        assert_eq!((failed.ok, failed.output.as_str()), (false, "nope"), "{failed:?}");
        assert!(!check(Path::new("/"), ".", &["sleep".into(), "5".into()], Duration::from_millis(200)).await.ok, "a check that hangs is stopped");
        assert!(!check(Path::new("/"), ".", &["no-such-program-xyz".into()], Duration::from_secs(5)).await.ok);
    }
}

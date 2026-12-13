//! Chuma. The clarity gate and the plan writer.
//!
//! His calls are plain agent runs, metered and watched like any other. What he
//! hands back is JSON, and the harness reads it with a parser. The gate itself
//! is a rule. An intake passes when it has no open questions, and nothing is
//! priced before that. [shelf: sweaty-shop/manual/work-modes] [shelf: sweaty-shop/manual/determinism]

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::budget::{self, Card, UsageLedger};
use crate::catalog::Catalog;
use crate::ctx::AppCtx;
use crate::event::{AgentId, Bus, Charge};
use crate::policy::Approvals;
use crate::router::{self, Outcome, Rules};
use crate::shift::ShiftStore;
use crate::staff::Staff;
use crate::workorder::{Ceiling, Plan, Priced, Report, Size, Stage, Status, WorkOrder, MAX_ATTEMPTS};

/// The router's kind for reading a brief.
pub const INTAKE: &str = "intake";
/// And for writing the order.
pub const PLAN: &str = "plan";
/// Every review is one kind, whoever runs it. Vex's audit is its own.
pub const REVIEW: &str = "review";
pub const AUDIT: &str = "security";
const VERIFY: &str = "verify";
/// Rounds of questions before Chuma closes the rest with his defaults and says so.
pub const MAX_ROUNDS: u8 = 4;
/// Rounds a goal gets before the loop is named and Chuma stops.
pub const GOAL_ROUNDS: u8 = 3;

/// Programs a done check may start with to be the goal's own check.
const PROGRAMS: &[&str] = &["cargo", "npm", "pnpm", "yarn", "python3", "python", "make", "sh", "bash", "test", "git", "node", "go", "pytest", "deno", "bun"];

/// One objective, kept alive across rounds. Plan, run, check, and again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Goal {
    pub objective: String,
    /// What Chuma reads on the next round. The objective, and what the last round left.
    pub brief: String,
    /// The command anyone can run to tell the whole goal is finished.
    pub check: Option<crate::workorder::Check>,
    pub ceiling: Ceiling,
    pub round: u8,
    pub spent: Charge,
    pub status: GoalStatus,
    pub note: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    #[default]
    Planning,
    Running,
    /// A round ended and the check is being run.
    Checking,
    Done,
    Stopped,
}

impl GoalStatus {
    pub fn word(self) -> &'static str {
        match self {
            GoalStatus::Planning => "planning",
            GoalStatus::Running => "running",
            GoalStatus::Checking => "checking",
            GoalStatus::Done => "done",
            GoalStatus::Stopped => "stopped",
        }
    }
}

impl Goal {
    pub fn new(objective: &str) -> Goal {
        let objective = objective.trim().to_string();
        Goal { brief: objective.clone(), objective, check: None, ceiling: Ceiling::default(), round: 0, spent: Charge::default(), status: GoalStatus::Planning, note: None }
    }

    /// The goal's check, when Chuma wrote one as the first done check.
    pub fn take_check(intake: &Intake) -> Option<crate::workorder::Check> {
        let mut words = intake.done_checks.first()?.split_whitespace();
        let program = words.next()?;
        PROGRAMS.contains(&program).then(|| crate::workorder::Check::Command { argv: std::iter::once(program).chain(words).map(str::to_string).collect(), cwd: ".".into() })
    }

    /// A round ended and its check ran. True when the goal is finished, by
    /// passing or by running out of what it was given.
    pub fn landed(&mut self, round_spent: Charge, passed: Option<bool>, output: &str) -> bool {
        self.spent += round_spent;
        match passed {
            Some(true) => {
                self.status = GoalStatus::Done;
                self.note = Some("its check passed".into());
                return true;
            }
            // No check was ever given. One round is the whole goal.
            None => {
                self.status = GoalStatus::Done;
                self.note = Some("no check was given, so one round is the whole goal".into());
                return true;
            }
            Some(false) => {
                self.status = GoalStatus::Checking;
                self.brief = format!("{}\n\n## What the last round left\n\nThe goal's check still fails. This is its output.\n{}", self.objective, cap_chars(output, 2_000));
            }
        }
        let out_of_rounds = self.round >= GOAL_ROUNDS;
        let out_of_credits = (self.ceiling.credits > 0.0 && self.spent.credits > self.ceiling.credits) || (self.ceiling.usd > 0.0 && self.spent.usd > self.ceiling.usd);
        if out_of_rounds || out_of_credits {
            self.status = GoalStatus::Stopped;
            self.note = Some(if out_of_rounds { format!("{GOAL_ROUNDS} rounds are up. The loop is named. A different approach is the next move") } else { "the goal's ceiling".into() });
        }
        out_of_rounds || out_of_credits
    }
}

fn cap_chars(text: &str, max: usize) -> String {
    let mut cut = text.len().min(max);
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text[..cut].to_string()
}

/// What a brief says, and what it left out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Intake {
    pub goal: String,
    #[serde(default)]
    pub in_scope: Vec<String>,
    #[serde(default)]
    pub out_of_scope: Vec<String>,
    #[serde(default)]
    pub done_checks: Vec<String>,
    #[serde(default)]
    pub open_questions: Vec<Question>,
    #[serde(default)]
    pub assumptions: Vec<String>,
    #[serde(default)]
    pub complete: bool,
    #[serde(default)]
    pub trivial: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    pub ask: String,
    /// Chuma's own answer, used when the boss says nothing.
    pub default: String,
    /// The boss's answer, once he gave one.
    #[serde(default)]
    pub answer: Option<String>,
}

impl Intake {
    /// The questions still waiting on the boss.
    pub fn open(&self) -> Vec<&Question> {
        self.open_questions.iter().filter(|q| q.answer.is_none()).collect()
    }

    /// The questions as the boss reads them. A default sits under each.
    pub fn questions_text(&self) -> String {
        let mut out = format!("{}\n\n", self.goal);
        for question in self.open_questions.iter().filter(|q| q.answer.is_none()) {
            out.push_str(&format!("{}  {}\n    default  {}\n", question.id, question.ask, question.default));
        }
        out.push_str("\nType an answer after a colon. A question left empty takes its default.");
        out
    }

    /// A draft the boss fills in. One line per question, the answer after the colon.
    pub fn reply_template(&self) -> String {
        self.open().iter().map(|q| format!("{}: \n", q.id)).collect()
    }
}

/// Where a brief stands between the boss and a plan.
#[derive(Debug, PartialEq)]
pub enum Gate {
    /// One small thing with no decision in it. The boss sends it straight, with no plan.
    Small,
    /// Loose. These go to the boss, every one with a default.
    Ask,
    /// Clear enough to price.
    Ready,
}

/// The clarity gate. It is a rule and not a judgment.
///
/// A trivial ask gets no plan. An intake with nothing open is clear. After the
/// last round it is clear too, and the questions left open were never worth
/// burning more quota on.
pub fn gate(intake: &Intake, round: u8) -> Gate {
    if intake.trivial {
        Gate::Small
    } else if intake.open().is_empty() || intake.complete || round >= MAX_ROUNDS {
        Gate::Ready
    } else {
        Gate::Ask
    }
}

/// Read the boss's reply against the questions. It is the template with his
/// words after the colons. An empty answer is the default. None when he wrote
/// something else, and then Chuma has to read it.
pub fn parse_reply(text: &str, intake: &Intake) -> Option<Intake> {
    let mut answers: Vec<(String, String)> = Vec::new();
    let mut open: Option<usize> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        let named = trimmed.split_once(':').and_then(|(id, _)| {
            let id = id.trim().to_ascii_lowercase();
            intake.open_questions.iter().find(|q| q.id.eq_ignore_ascii_case(&id)).map(|q| (q.id.clone(), trimmed.len() == 0))
        });
        match named {
            Some((id, _)) => {
                let said = trimmed.split_once(':').map_or("", |(_, rest)| rest.trim()).to_string();
                answers.push((id, said));
                open = Some(answers.len() - 1);
            }
            None => match open {
                // A line under a question belongs to its answer.
                Some(at) if !trimmed.is_empty() => {
                    let said = &mut answers[at].1;
                    if !said.is_empty() {
                        said.push(' ');
                    }
                    said.push_str(trimmed);
                }
                _ => {}
            },
        }
    }
    if answers.is_empty() {
        return None;
    }
    let mut next = intake.clone();
    for question in &mut next.open_questions {
        question.answer = answers.iter().find(|(id, _)| *id == question.id).and_then(|(_, said)| (!said.is_empty()).then(|| said.clone()));
    }
    Some(next)
}

// ---- the JSON Chuma sends ----

/// The first JSON value in a reply, wherever the model put it.
pub fn parse_json<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
    for candidate in candidates(text) {
        if let Ok(value) = serde_json::from_str::<T>(candidate) {
            return Ok(value);
        }
    }
    Err("the reply holds no JSON the harness can read".into())
}

/// Every stretch of a reply that might be one whole object, best guess first.
fn candidates(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    // A fenced block, with or without a language tag.
    while let Some(start) = rest.find("```") {
        let after = &rest[start + 3..];
        let end = after.find("```").unwrap_or(after.len());
        if let Some(object) = slice_object(&after[..end]) {
            out.push(object);
        }
        rest = &after[end..];
    }
    // Bare, with or without prose around it. The widest first, then each brace before it.
    if let Some(from) = text.find('{') {
        let tail = &text[from..];
        out.extend(tail.rmatch_indices('}').take(24).map(|(at, _)| &tail[..at + 1]));
    }
    out
}

fn slice_object(text: &str) -> Option<&str> {
    let from = text.find('{')?;
    let to = text.rfind('}')?;
    (to > from).then(|| &text[from..to + 1])
}

/// What a model wrote, in the shapes the rest of the Shop reads. Trimmed, lower
/// case where ids are, and with nothing empty left in a list.
pub fn tidy_order(order: &mut WorkOrder) {
    let fold = |text: &mut String| *text = text.trim().to_string();
    fold(&mut order.goal);
    for text in &mut order.risks {
        fold(text);
    }
    order.risks.retain(|risk| !risk.is_empty());
    for (index, unit) in order.units.iter_mut().enumerate() {
        for text in [&mut unit.id, &mut unit.kind, &mut unit.lead] {
            *text = text.trim().to_ascii_lowercase();
        }
        // A unit with no id gets one, so the boss can name it and so can a dependency.
        if unit.id.is_empty() {
            unit.id = format!("unit-{}", index + 1);
        }
        for text in [&mut unit.title, &mut unit.outcome] {
            fold(text);
        }
        match &mut unit.check {
            crate::workorder::Check::Command { argv, cwd } => {
                for word in argv {
                    fold(word);
                }
                fold(cwd);
            }
            crate::workorder::Check::Judge { criterion } => fold(criterion),
        }
        for text in unit.files.iter_mut().chain(unit.depends_on.iter_mut()).chain(unit.context.pieces.iter_mut()).chain(unit.context.skills.iter_mut()).chain(unit.context.dependencies.iter_mut()).chain(unit.context.files.iter_mut()) {
            fold(text);
        }
        unit.files.retain(|file| !file.is_empty());
        unit.depends_on.retain(|dep| !dep.is_empty());
        unit.depends_on.iter_mut().for_each(|dep| *dep = dep.to_ascii_lowercase());
        unit.context.dependencies.iter_mut().for_each(|dep| *dep = dep.to_ascii_lowercase());
    }
}

/// An intake gets the same care. Question ids are lower case and never repeat.
pub fn tidy_intake(intake: &mut Intake) {
    let fold = |text: &mut String| *text = text.trim().to_string();
    fold(&mut intake.goal);
    for list in [&mut intake.in_scope, &mut intake.out_of_scope, &mut intake.done_checks, &mut intake.assumptions] {
        for text in list.iter_mut() {
            fold(text);
        }
        list.retain(|text| !text.is_empty());
    }
    let mut seen: Vec<String> = Vec::new();
    for (index, question) in intake.open_questions.iter_mut().enumerate() {
        question.id = question.id.trim().to_ascii_lowercase();
        if question.id.is_empty() || seen.contains(&question.id) {
            question.id = format!("q{}", index + 1);
        }
        seen.push(question.id.clone());
        fold(&mut question.ask);
        fold(&mut question.default);
    }
    intake.open_questions.retain(|question| !question.ask.is_empty());
}

// ---- the prompts ----

const INTAKE_SHAPE: &str = r#"{"goal": "one sentence", "in_scope": [], "out_of_scope": [], "done_checks": [], "open_questions": [{"id": "q1", "ask": "", "default": ""}], "assumptions": [], "complete": false, "trivial": false}"#;

pub fn intake_prompt(brief: &str, previous: Option<(&Intake, &str)>, round: u8) -> String {
    let mut out = format!(
        "Take the intake of a brief. Reply with JSON only. One object, nothing before it and nothing after it.\n\n{}\n\n", INTAKE_SHAPE
    );
    out.push_str(
        "- The goal is one sentence. Done checks say how anyone can tell the work is finished.\n\
         - A loose brief asks. A brief that already states the goal, the scope, and the checks is complete, and complete means no questions. Asking again what the brief answered wastes the quota this gate protects.\n\
         - No cap on the count of questions. Batch every open one, and put your own best answer beside each as its default. A question with no default you would defend is a question to drop.\n\
         - trivial is true when the ask is one small thing with no decision in it.\n\
         - complete is true when nothing left would change the plan.\n\
         - Look at the project when the answer is in it. Never ask what the files already say.\n",
    );
    if let Some((intake, reply)) = previous {
        out.push_str("\n## The intake so far\n\n");
        out.push_str(&serde_json::to_string_pretty(intake).unwrap_or_default());
        out.push_str("\n\n## What the boss said\n\n");
        out.push_str(reply.trim());
        out.push('\n');
        if round >= MAX_ROUNDS {
            out.push_str("\nThis is the last round. Close what is left with your defaults, move each one to assumptions, and set complete to true.\n");
        } else {
            out.push_str(&format!("\nThis is round {round} of {MAX_ROUNDS}. A question he answered stays closed, with his answer. Ask only what is still open.\n"));
        }
    }
    out.push_str("\n## The brief\n\n");
    out.push_str(brief.trim());
    out.push('\n');
    out
}

const ORDER_SHAPE: &str = r#"{
  "goal": "one sentence",
  "units": [{
    "id": "lower-case-dashes",
    "title": "a few words",
    "outcome": "one sentence, what is true when it is done",
    "check": {"type": "command", "argv": ["cargo", "test"], "cwd": "."},
    "files": ["src/parse.rs"],
    "depends_on": ["another-unit-id"],
    "kind": "code",
    "size": "M",
    "persona": 0.0,
    "lead": "grace",
    "polish": false,
    "sensitive": false,
    "context": {"pieces": [], "skills": [], "dependencies": [], "files": [], "max_tokens": 2000}
  }],
  "merge": "ask",
  "risks": ["one failure mode per line"]
}"#;

pub fn plan_prompt(brief: &str, intake: &Intake, rules: &Rules, staff: &Staff) -> String {
    let kinds = rules.known().join(", ");
    let payroll: Vec<String> = staff.all().map(|p| format!("{} ({})", p.id, if p.title.is_empty() { p.role.as_str() } else { p.title.as_str() })).collect();
    let payroll = payroll.join(", ");
    let mut out = String::from("Write the work order for this brief. Reply with JSON only. One object, nothing before it and nothing after it.\n\n");
    out.push_str(ORDER_SHAPE);
    out.push('\n');
    out.push_str(&format!(
        "- Atomize. One outcome and one check per unit. A unit is small enough that the cheapest model which can pass it does. Another agent must tell it is done from the check alone.\n\
         - A check is a command wherever one can exist. {{\"type\": \"judge\", \"criterion\": \"...\"}} is the fallback, only where no command can decide. Every judge check is flagged to the boss.\n\
         - Read the project before you scope files. Each unit lists the files it may touch, and two units that could run side by side never share one.\n\
         - depends_on names the units that must be accepted first. Leave it out when there are none.\n\
         - context is optional. Name only required bookshelf pieces, skills, reference files, and dependency result manifests. Keep max_tokens at 2000 unless the unit needs less.\n\
         - size is S, M, or L. kinds are {kinds}.\n\
         - The lead accepts a contractor's work before it moves. payroll, one of these: {payroll}.\n\
         - polish is true for a polished feature. Peter tries to break it after the lead.\n\
         - sensitive is true for anything touching keys, money, auth, or chain. Vex audits it after the lead.\n\
         - persona is a weight from 0.0 to 1.0. Mechanical units take 0. Judgment, design taste, and writing for a client take a high one.\n\
         - risks are the failure modes, one line each. Name what could fail. A conceded risk raises credibility with this boss.\n\
         - merge is ask, auto, or never.\n\n"
    ));
    out.push_str("## The brief\n\n");
    out.push_str(brief.trim());
    out.push_str("\n\n## The intake\n\n");
    out.push_str(&serde_json::to_string_pretty(intake).unwrap_or_default());
    out.push('\n');
    out
}

/// One more turn in the same thread, with every problem named.
pub fn repair_prompt(order: &WorkOrder, report: &Report) -> String {
    let mut out = String::from("The work order did not pass validation. Fix every problem and send the whole order again as JSON only.\n\n");
    for problem in &report.problems {
        match &problem.unit {
            Some(unit) => out.push_str(&format!("- {unit}: {}\n", problem.text)),
            None => out.push_str(&format!("- {}\n", problem.text)),
        }
    }
    out.push_str("\n## What you sent\n\n");
    out.push_str(&serde_json::to_string_pretty(order).unwrap_or_default());
    out.push('\n');
    out
}

// ---- pricing ----

/// What anything costs right now.
pub struct Market<'a> {
    pub catalog: &'a Catalog,
    pub rules: &'a Rules,
    pub staff: &'a Staff,
    pub results: &'a [Outcome],
    pub ledger: &'a UsageLedger,
    pub spent: &'a HashMap<String, Charge>,
    pub blocked: &'a [String],
    pub at: DateTime<Utc>,
}

/// A brief that cleared the gate, planned, and priced. Waiting on the boss.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    pub brief: String,
    pub intake: Intake,
    pub plan: Plan,
    /// Every model run, in unit order. A unit's work, then its gates.
    pub lines: Vec<Priced>,
    pub card: Card,
}

/// Price an order. Each unit's work, its lead's review, and Peter and Vex where the unit calls for them.
pub fn price(order: &WorkOrder, market: &Market) -> Result<Vec<Priced>, String> {
    let mut lines = Vec::new();
    for unit in &order.units {
        let one = |stage: Stage, kind: &str, size: Size, who: &str| -> Result<Priced, String> {
            let pick = router::route(
                market.rules,
                market.catalog,
                market.results,
                &router::Ask { kind, size, at: market.at, spent: market.spent, blocked: market.blocked, named: None },
            )
            .ok_or_else(|| format!("no model can run the {kind} of unit {}", unit.id))?;
            Ok(Priced { unit: unit.id.clone(), stage, who: who.to_string(), pick })
        };
        lines.push(one(Stage::Work, &unit.kind, unit.size, "")?);
        // A review is six turns of reading. Measured, it costs what a medium unit costs.
        lines.push(one(Stage::Lead, REVIEW, Size::M, &unit.lead)?);
        if unit.polish {
            let qa = market.staff.role("qa").ok_or_else(|| format!("unit {} needs a staff profile with role qa", unit.id))?;
            lines.push(one(Stage::Polish, VERIFY, Size::M, &qa.id)?);
        }
        if unit.sensitive {
            let security = market.staff.role("security").ok_or_else(|| format!("unit {} needs a staff profile with role security", unit.id))?;
            lines.push(one(Stage::Audit, AUDIT, Size::M, &security.id)?);
        }
    }
    Ok(lines)
}

/// The ceiling Chuma proposes. The estimate times the overrun ratio, a turn count
/// that fits two attempts and the gates, and an hour per wave.
pub fn ceiling(order: &WorkOrder, card: &Card, max_turns: u32, ratio: f64) -> Ceiling {
    let waves = order.waves().len().max(1) as u32;
    Ceiling {
        credits: (card.credits * ratio).max(0.01),
        usd: card.usd * ratio,
        turns: order.units.len() as u32 * (max_turns * MAX_ATTEMPTS as u32 + 24),
        minutes: waves * 60,
    }
}

/// Plan, price, and cap an order that already passed validation.
pub fn propose(brief: &str, intake: Intake, mut order: WorkOrder, market: &Market, max_turns: u32, ratio: f64) -> Result<Proposal, String> {
    let lines = price(&order, market)?;
    let card = budget::card(&lines, market.catalog, market.ledger, market.at);
    order.ceiling = ceiling(&order, &card, max_turns, ratio);
    let mut plan = Plan::new(order, Status::Waiting);
    plan.price_from(&lines);
    Ok(Proposal { brief: brief.trim().to_string(), intake, plan, lines, card })
}

/// The ids on the payroll.
pub fn payroll(staff: &Staff) -> Vec<String> {
    staff.all().map(|p| p.id.clone()).collect()
}

// ---- the model calls ----

/// One run by Chuma, in his own thread. A later round remembers the last.
async fn run(
    shop: &Arc<AppCtx>,
    store: &Arc<ShiftStore>,
    bus: &Bus,
    approvals: Option<Approvals>,
    kind: &str,
    task: String,
    shown: &str,
    max_turns: u32,
    token: CancellationToken,
) -> Result<String, String> {
    let foreman = shop.staff.foreman().ok_or("planning needs a staff profile with role foreman; configure a roster book or use a contractor")?;
    let foreman_id = foreman.id.clone();
    let foreman_name = foreman.name.clone();
    let blocked = router::blocked(shop).await;
    let pick = router::pick(shop, kind, Size::L, &blocked, None).ok_or("no model can take the work right now")?;
    let persona = shop.router.kind(kind).map_or(0.0, |k| k.persona);
    let history = crate::agent::history_from_log(store, &AgentId::from(foreman_id.as_str()));
    let mut last = String::from("never ran");
    for attempt in 0..2 {
        // A thinking model can spend its whole output budget before it writes a
        // word. Live, an intake thought for 8,192 tokens and said nothing. One
        // more try, on a short fuse, and the same history as the first.
        let text = if attempt == 0 { task.clone() } else { format!("{task}\n\n{SHORT_FUSE}") };
        let mut spec = crate::agent::spec_for(shop, &text, Some(&foreman_id), pick.model.clone(), pick.effort.clone(), persona, Some(max_turns), history.clone()).map_err(|e| format!("{e:#}"))?;
        spec.shown = Some(shown.to_string());
        let summary = crate::agent::run(shop.clone(), store.clone(), bus.clone(), approvals.clone(), spec, token.clone()).await;
        if !summary.reply.trim().is_empty() {
            return Ok(summary.reply);
        }
        last = summary.reason;
        if token.is_cancelled() {
            break;
        }
        if attempt == 0 {
            bus.publish(crate::event::Event::Notice { text: format!("{foreman_name} {last}. Tries once more on a short fuse") });
        }
    }
    Err(format!("{foreman_name} stopped before answering. {last}"))
}

/// What a thinking model is told when it thought past its output and said nothing.
const SHORT_FUSE: &str = "Your last answer came back empty. You thought past the output limit. Answer now, in the shape asked for, and keep the reasoning to a few sentences before you write it.";

/// Chuma reads a brief. `previous` is the intake so far and what the boss said to it.
pub async fn read(
    shop: &Arc<AppCtx>,
    store: &Arc<ShiftStore>,
    bus: &Bus,
    brief: &str,
    previous: Option<(&Intake, &str)>,
    round: u8,
    token: CancellationToken,
) -> Result<Intake, String> {
    let prompt = intake_prompt(brief, previous, round);
    let reply = run(shop, store, bus, None, INTAKE, prompt, &format!("intake of the brief, round {round}"), 8, token).await?;
    let mut intake: Intake = parse_json(&reply)?;
    tidy_intake(&mut intake);
    Ok(intake)
}

/// Chuma writes the order. A plan that fails validation gets one repair round,
/// in the same thread, with every problem named.
pub async fn write(
    shop: &Arc<AppCtx>,
    store: &Arc<ShiftStore>,
    bus: &Bus,
    approvals: Option<Approvals>,
    brief: &str,
    intake: &Intake,
    token: CancellationToken,
) -> Result<WorkOrder, String> {
    let prompt = plan_prompt(brief, intake, &shop.router, &shop.staff);
    let reply = run(shop, store, bus, approvals.clone(), PLAN, prompt, "write the work order", 12, token.clone()).await?;
    let mut order: WorkOrder = parse_json(&reply)?;
    tidy_order(&mut order);
    let report = crate::workorder::validate(&order, &shop.router.known(), &shop.staff);
    if report.is_clear() {
        return Ok(order);
    }
    let reply = run(shop, store, bus, approvals, PLAN, repair_prompt(&order, &report), "repair the work order", 8, token).await?;
    let mut order: WorkOrder = parse_json(&reply)?;
    tidy_order(&mut order);
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Paths;
    use crate::workorder::Unit;

    fn question(id: &str) -> Question {
        Question { id: id.into(), ask: format!("Which {id}?"), default: "the safe one".into(), answer: None }
    }

    fn intake(questions: &[&str]) -> Intake {
        Intake { goal: "Ship it".into(), open_questions: questions.iter().map(|id| question(id)).collect(), ..Default::default() }
    }

    #[test]
    fn the_gate_is_a_rule() {
        assert_eq!(gate(&intake(&["q1", "q2"]), 0), Gate::Ask, "loose spec, ask");
        assert_eq!(gate(&intake(&[]), 0), Gate::Ready, "complete spec, go");
        let mut said = intake(&["q1", "q2"]);
        said.open_questions[0].answer = Some("yes".into());
        assert_eq!(gate(&said, 1), Gate::Ask, "one is still open");
        said.open_questions[1].answer = Some("no".into());
        assert_eq!(gate(&said, 1), Gate::Ready, "everything answered");
        let mut small = intake(&["q1"]);
        small.trivial = true;
        assert_eq!(gate(&small, 0), Gate::Small, "a small ask stays small");
        assert_eq!(gate(&intake(&["q1"]), MAX_ROUNDS), Gate::Ready, "the last round closes it");
        let mut done = intake(&["q1"]);
        done.complete = true;
        assert_eq!(gate(&done, 1), Gate::Ready, "complete outranks a leftover question");
    }

    #[test]
    fn a_reply_in_the_template_answers_questions_and_a_blank_takes_the_default() {
        let asked = intake(&["q1", "q2", "q3"]);
        let text = "q1: use sqlite\nq3: the third one\n  and a second line of it\nq2: \n";
        let answered = parse_reply(text, &asked).expect("the template");
        assert_eq!(answered.open_questions[0].answer.as_deref(), Some("use sqlite"));
        assert_eq!(answered.open_questions[2].answer.as_deref(), Some("the third one and a second line of it"));
        assert_eq!(answered.open_questions[1].answer, None, "blank means the default");
        assert_eq!(answered.open().len(), 1);
        assert!(answered.questions_text().contains("q2  Which q2?") && answered.questions_text().contains("default  the safe one") && !answered.questions_text().contains("Which q1?"));
        assert_eq!(asked.reply_template(), "q1: \nq2: \nq3: \n");
        assert_eq!(parse_reply("Do whatever you think is best", &asked), None, "free words go to Chuma");
        assert_eq!(parse_reply("Q2: SHOUTED", &asked).unwrap().open_questions[1].answer.as_deref(), Some("SHOUTED"), "the id matches in any case");
    }

    #[test]
    fn json_is_found_in_a_fence_in_prose_and_nowhere() {
        #[derive(Deserialize, PartialEq, Debug)]
        struct Pair {
            a: u32,
        }
        assert_eq!(parse_json::<Pair>("Here it is.\n```json\n{\"a\": 1}\n```\nHope that helps.").unwrap(), Pair { a: 1 });
        assert_eq!(parse_json::<Pair>("Sure! {\"a\": 2} Anything else?").unwrap(), Pair { a: 2 }, "first brace to last");
        assert_eq!(parse_json::<Pair>("```json\n{\"a\": 3}\n```").unwrap(), Pair { a: 3 });
        assert!(parse_json::<Pair>("no braces here").is_err());
        assert!(parse_json::<Pair>("```json\n{\"a\": \"nine\"}\n```").is_err(), "the right shape with the wrong types is not forced through");
    }

    #[test]
    fn a_prose_tail_with_braces_does_not_break_the_object() {
        #[derive(Deserialize, PartialEq, Debug)]
        struct Pair {
            a: u32,
            b: String,
        }
        let text = "{\"a\": 4, \"b\": \"x}\"}\nNotes {not json} and {more} of it";
        assert_eq!(parse_json::<Pair>(text).unwrap(), Pair { a: 4, b: "x}".into() }, "each closing brace is tried until one ends the object");
    }

    #[test]
    fn what_a_model_wrote_is_tidied_not_trusted() {
        let json = r#"{"goal": " Ship ", "units": [{"id": " Parse-Core ", "title": " Do it ", "outcome": " It parses ", "check": {"type": "command", "argv": [" cargo ", " test "]}, "files": [" src/p.rs ", ""], "depends_on": [" Other-Unit ", ""], "kind": " Code ", "size": "m", "persona": 0.2, "lead": " Grace "}], "merge": "auto", "risks": [" A cycle ", " "]}"#;
        let mut order: WorkOrder = parse_json(json).unwrap();
        assert_eq!(order.merge, crate::workorder::Merge::Auto);
        assert_eq!(order.units[0].size, Size::M, "a size reads in any case");
        assert_eq!(order.units[0].check.text(), r#"" cargo " " test ""#, "a missing cwd is the root, and nothing is tidied yet");
        tidy_order(&mut order);
        let unit = &order.units[0];
        assert_eq!((unit.id.as_str(), unit.kind.as_str(), unit.lead.as_str()), ("parse-core", "code", "grace"));
        assert_eq!(unit.check.text(), "cargo test");
        assert_eq!((unit.files.len(), unit.depends_on.len(), order.risks.len()), (1, 1, 1));
        assert_eq!(unit.depends_on[0], "other-unit");

        let mut raw: Intake = parse_json(r#"{"goal": "g", "open_questions": [{"id": "Q1", "ask": " Why? ", "default": " because "}, {"id": "q1", "ask": " Which? ", "default": " that "}, {"id": "", "ask": "none", "default": "x"}]}"#).unwrap();
        tidy_intake(&mut raw);
        let ids: Vec<&str> = raw.open_questions.iter().map(|q| q.id.as_str()).collect();
        assert_eq!(ids, vec!["q1", "q2", "q3"], "a repeated id and a missing one get fresh numbers. {ids:?}");
        assert_eq!(raw.open_questions[0].ask, "Why?");
        assert!(parse_json::<Intake>("{\"goal\": \"g\", \"complete\": true, \"mood\": \"fine\"}").is_ok(), "a field nobody reads is ignored");
    }

    #[test]
    fn the_prompts_carry_the_schema_the_brief_and_the_payroll() {
        let paths = Paths::detect();
        let staff = crate::staff::tests::fixture();
        let rules = Rules::load(&paths).unwrap();
        let asked = intake(&["q1"]);
        let first = intake_prompt("Build a parser", None, 0);
        assert!(first.contains("\"open_questions\"") && first.contains("## The brief\n\nBuild a parser") && first.ends_with('\n'));
        assert!(!first.contains("round"), "the first round says nothing about rounds");
        let again = intake_prompt("Build a parser", Some((&asked, "sqlite")), MAX_ROUNDS);
        assert!(again.contains("## What the boss said\n\nsqlite") && again.contains("last round") && again.contains("\"default\": \"the safe one\""));
        let plan = plan_prompt("Build a parser", &asked, &rules, &staff);
        for needle in ["\"type\": \"command\"", "\"type\": \"judge\"", "code_small, design", "grace (", "peter", "vex", "## The intake"] {
            assert!(plan.contains(needle), "{needle}");
        }
        let report = Report { problems: vec![crate::workorder::Problem { unit: Some("a".into()), text: "No title".into() }, crate::workorder::Problem { unit: None, text: "The order has no goal".into() }], warnings: vec![] };
        let repair = repair_prompt(&WorkOrder { goal: "g".into(), units: vec![], ceiling: Ceiling::default(), merge: Default::default(), risks: vec![] }, &report);
        assert!(repair.contains("- a: No title") && repair.contains("- The order has no goal") && repair.contains("send the whole order again"));
    }

    fn unit(id: &str, polish: bool, sensitive: bool) -> Unit {
        Unit {
            id: id.into(),
            title: "t".into(),
            outcome: "o".into(),
            check: crate::workorder::Check::Command { argv: vec!["true".into()], cwd: ".".into() },
            files: vec![],
            depends_on: vec![],
            kind: "code_small".into(),
            size: Size::S,
            persona: 0.0,
            lead: "chuma".into(),
            polish,
            sensitive,
            context: Default::default(),
        }
    }

    fn goods(dir: &tempfile::TempDir) -> (Catalog, Rules, UsageLedger) {
        let paths = Paths { data_dir: dir.path().to_path_buf(), ..Paths::detect() };
        (Catalog::load(&paths).unwrap(), Rules::load(&paths).unwrap(), UsageLedger::open(&paths).unwrap())
    }

    fn spent() -> HashMap<String, Charge> {
        HashMap::new()
    }

    fn market<'a>(catalog: &'a Catalog, rules: &'a Rules, staff: &'a Staff, ledger: &'a UsageLedger, spent: &'a HashMap<String, Charge>, results: &'a [Outcome]) -> Market<'a> {
        Market { catalog, rules, staff, results, ledger, spent, blocked: &[], at: Utc::now() }
    }

    #[test]
    fn an_order_is_priced_with_its_gates_and_capped() {
        let dir = tempfile::tempdir().unwrap();
        let (catalog, rules, ledger) = goods(&dir);
        let (spent, results) = (spent(), Vec::new());
        let staff = crate::staff::tests::fixture();
        let market = market(&catalog, &rules, &staff, &ledger, &spent, &results);
        let order = WorkOrder {
            goal: "g".into(),
            units: vec![unit("plain", false, false), unit("both", true, true)],
            ceiling: Ceiling::default(),
            merge: Default::default(),
            risks: vec![],
        };
        let lines = price(&order, &market).unwrap();
        let stages: Vec<(String, Stage)> = lines.iter().map(|l| (l.unit.clone(), l.stage)).collect();
        assert_eq!(stages, vec![("plain".into(), Stage::Work), ("plain".into(), Stage::Lead), ("both".into(), Stage::Work), ("both".into(), Stage::Lead), ("both".into(), Stage::Polish), ("both".into(), Stage::Audit)], "work, then the gates in the order they run");
        assert_eq!(lines.iter().filter(|l| l.stage == Stage::Polish).next().unwrap().who, "peter");
        assert!(lines.iter().filter(|l| l.stage == Stage::Audit).all(|l| l.who == "vex" && l.pick.model == "glm-5.3"), "an audit takes the best published security numbers. {:?}", lines.iter().filter(|l| l.stage == Stage::Audit).next().unwrap().pick);

        let proposal = propose("Build a parser", intake(&[]), order, &market, 12, 1.5).unwrap();
        assert_eq!(proposal.plan.status, Status::Waiting);
        assert_eq!(proposal.plan.estimated.credits, proposal.card.credits, "the whole order carries its estimate");
        assert_eq!(proposal.plan.progress[0].estimate, Some(lines.iter().filter(|l| l.unit == "plain").fold(Charge::default(), |sum, l| sum + l.pick.charge)), "and each unit carries its own");
        assert!((proposal.plan.order.ceiling.credits - proposal.card.credits * 1.5).abs() < 1e-9);
        assert_eq!(proposal.plan.order.ceiling.turns, 2 * (12 * MAX_ATTEMPTS as u32 + 24));
        assert_eq!(proposal.plan.order.ceiling.minutes, 60, "one wave, both units start together");
        assert_eq!(proposal.plan.estimate("plain", &proposal.lines), lines.iter().filter(|l| l.unit == "plain").fold(Charge::default(), |sum, l| sum + l.pick.charge));
        assert!(proposal.card.credits > 0.0 && proposal.card.usd == 0.0, "subscriptions first. {:?}", proposal.card.per_model);
    }

    #[test]
    fn a_goal_keeps_going_until_its_check_passes_or_it_runs_out() {
        let mut asked = intake(&[]);
        asked.done_checks = vec!["Make it good".into()];
        assert!(Goal::take_check(&asked).is_none(), "a sentence is not a command");
        asked.done_checks = vec!["cargo test --all".into()];
        assert_eq!(Goal::take_check(&asked).unwrap().text(), "cargo test --all");

        let mut goal = Goal::new("Ship the parser");
        goal.check = Goal::take_check(&asked);
        goal.ceiling = Ceiling { credits: 30.0, usd: 0.0, turns: 0, minutes: 0 };
        goal.round = 1;
        assert!(!goal.landed(Charge::credits(10.0), Some(false), "3 tests failed"), "a failing check goes round again");
        assert_eq!(goal.status, GoalStatus::Checking);
        assert!(goal.brief.starts_with("Ship the parser") && goal.brief.contains("3 tests failed"), "the next round reads what the last one left");
        goal.round = 2;
        assert!(!goal.landed(Charge::credits(10.0), Some(false), "1 test failed"));
        goal.round = 3;
        assert!(goal.landed(Charge::credits(10.0), Some(false), "1 test failed"), "three rounds and the loop is named");
        assert_eq!(goal.status, GoalStatus::Stopped);
        assert!(goal.note.as_deref().unwrap().contains("loop is named"));
        assert_eq!(goal.spent, Charge::credits(30.0));

        let mut goal = Goal::new("Ship the parser");
        assert!(goal.landed(Charge::default(), None, ""), "no check, one round");
        assert_eq!(goal.status, GoalStatus::Done);
        let mut goal = Goal::new("x");
        goal.ceiling = Ceiling { credits: 5.0, usd: 0.0, turns: 0, minutes: 0 };
        goal.round = 1;
        assert!(goal.landed(Charge::credits(9.0), Some(false), "nope"), "the ceiling stops it");
        assert_eq!(goal.status, GoalStatus::Stopped);
        let json = serde_json::to_string(&goal).unwrap();
        assert!(json.contains("stopped"), "{json}");
    }

    #[test]
    fn a_kind_the_router_does_not_know_cannot_be_priced() {
        let dir = tempfile::tempdir().unwrap();
        let (catalog, rules, ledger) = goods(&dir);
        let (spent, results) = (spent(), Vec::new());
        let staff = crate::staff::tests::fixture();
        let market = market(&catalog, &rules, &staff, &ledger, &spent, &results);
        let mut odd = unit("odd", false, false);
        odd.kind = "vibes".into();
        let order = WorkOrder { goal: "g".into(), units: vec![odd], ceiling: Ceiling::default(), merge: Default::default(), risks: vec![] };
        assert!(price(&order, &market).unwrap_err().contains("vibes"));
        assert_eq!(payroll(&crate::staff::tests::fixture()).len(), 4);
    }
}

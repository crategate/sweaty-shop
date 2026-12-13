//! The Work Order. One goal, atomized into units small enough for the cheapest
//! model that can pass, each with a check another agent can run.
//!
//! Validation is a pure function. An order reaches the boss only after it has
//! no problems, so a bad plan cannot be approved.
//! [shelf: sweaty-shop/manual/work-modes] [shelf: sweaty-shop/manual/determinism]

use serde::{Deserialize, Serialize};

use crate::event::Charge;
use crate::router::Pick;

/// A unit's size class. It sets the token estimate until the ledger knows better.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Size {
    S,
    M,
    L,
}

// A plan is written by a model, so the class is read in any case it arrives in.
impl<'de> Deserialize<'de> for Size {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Size, D::Error> {
        let text = String::deserialize(deserializer)?;
        match text.trim().to_ascii_lowercase().as_str() {
            "s" => Ok(Size::S),
            "m" => Ok(Size::M),
            "l" => Ok(Size::L),
            _ => Err(serde::de::Error::custom(format!("{text} is not a size. S, M, or L"))),
        }
    }
}

/// One model run on a card. A unit's work, or one of the gates on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// The contractor does the unit.
    Work,
    /// The unit's lead accepts it before it moves.
    Lead,
    /// Peter tries to break a polished feature.
    Polish,
    /// Vex audits anything sensitive.
    Audit,
}

impl Stage {
    pub fn word(self) -> &'static str {
        match self {
            Stage::Work => "work",
            Stage::Lead => "lead",
            Stage::Polish => "polish",
            Stage::Audit => "audit",
        }
    }
}

/// A run with its model, its effort, and what it is estimated to cost.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Priced {
    pub unit: String,
    pub stage: Stage,
    /// Who runs it. A contractor's badge is assigned when the unit starts.
    #[serde(default)]
    pub who: String,
    pub pick: Pick,
}

/// Every unit has exactly one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Check {
    /// An argv and a cwd. Exit 0 passes. This is the target.
    Command {
        argv: Vec<String>,
        /// Relative to the unit's working tree. Empty or `.` is its root.
        #[serde(default)]
        cwd: String,
    },
    /// A written criterion a reviewer reads. A fallback, and flagged in the plan.
    Judge { criterion: String },
}

impl Check {
    /// Whether the check is a model's opinion. The plan flags every one.
    pub fn is_judge(&self) -> bool {
        matches!(self, Check::Judge { .. })
    }

    /// The check as a person reads it.
    pub fn text(&self) -> String {
        match self {
            Check::Command { argv, cwd } => {
                let joined = argv.iter().map(|word| if word.contains(' ') { format!("{word:?}") } else { word.clone() }).collect::<Vec<_>>().join(" ");
                if cwd.is_empty() || cwd == "." { joined } else { format!("(in {cwd}) {joined}") }
            }
            Check::Judge { criterion } => criterion.clone(),
        }
    }
}

fn default_context_tokens() -> usize {
    2_000
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnitContext {
    #[serde(default)]
    pub pieces: Vec<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default = "default_context_tokens")]
    pub max_tokens: usize,
}

impl UnitContext {
    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty() && self.skills.is_empty() && self.dependencies.is_empty() && self.files.is_empty()
    }
}

impl Default for UnitContext {
    fn default() -> Self {
        Self { pieces: Vec::new(), skills: Vec::new(), dependencies: Vec::new(), files: Vec::new(), max_tokens: default_context_tokens() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Unit {
    pub id: String,
    pub title: String,
    /// One outcome, in a sentence.
    pub outcome: String,
    pub check: Check,
    /// The files the unit may touch. Empty means the whole project.
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// The router's kind. It sets the floor and the size.
    pub kind: String,
    pub size: Size,
    /// How much of the profile's character rides along. Mechanical units run at 0.
    #[serde(default)]
    pub persona: f64,
    /// The staff member who accepts the work before it moves.
    pub lead: String,
    /// A polished feature goes to Peter in a fresh context.
    #[serde(default)]
    pub polish: bool,
    /// Anything touching keys, money, auth, or chain goes to Vex.
    #[serde(default)]
    pub sensitive: bool,
    /// Named context for this unit and its fresh review stages.
    #[serde(default)]
    pub context: UnitContext,
}

/// What happens to a verified unit's branch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Merge {
    /// The boss merges from the Work Order view. The default.
    #[default]
    Ask,
    /// Verified units merge on their own, in dependency order.
    Auto,
    /// Branches stay where they are.
    Never,
}

/// What the whole order may spend. Any one of these ends it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Ceiling {
    pub credits: f64,
    pub usd: f64,
    #[serde(default)]
    pub turns: u32,
    #[serde(default)]
    pub minutes: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkOrder {
    pub goal: String,
    pub units: Vec<Unit>,
    /// Set by the harness from the card. A plan that arrives without one has none, and cannot run.
    #[serde(default)]
    pub ceiling: Ceiling,
    #[serde(default)]
    pub merge: Merge,
    /// Failure modes, one line each. Concessions raise credibility with this boss.
    #[serde(default)]
    pub risks: Vec<String>,
}

impl WorkOrder {
    pub fn unit(&self, id: &str) -> Option<&Unit> {
        self.units.iter().find(|u| u.id == id)
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.units.iter().position(|unit| unit.id == id)
    }

    /// Units in waves. Every unit sits in the wave after the last of its
    /// dependencies. Units in one wave never wait on each other.
    /// Call it on a validated order, where every dependency exists.
    pub fn waves(&self) -> Vec<Vec<usize>> {
        let mut placed = vec![false; self.units.len()];
        let mut waves = Vec::new();
        loop {
            let wave: Vec<usize> = (0..self.units.len())
                .filter(|index| !placed[*index])
                .filter(|index| self.units[*index].depends_on.iter().all(|dep| self.index_of(dep).is_some_and(|at| placed[at])))
                .collect();
            if wave.is_empty() {
                break;
            }
            for index in &wave {
                placed[*index] = true;
            }
            waves.push(wave);
        }
        waves
    }
}

/// A problem keeps an order from the boss. A warning goes on the card.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Problem {
    /// The unit it is about. None when it is about the whole order.
    #[serde(default)]
    pub unit: Option<String>,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub problems: Vec<Problem>,
    pub warnings: Vec<Problem>,
}

impl Report {
    pub fn is_clear(&self) -> bool {
        self.problems.is_empty()
    }
}

fn unit_id_ok(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 40
        && bytes[0].is_ascii_lowercase()
        && bytes[0].is_ascii_alphanumeric()
        && bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Check an order against everything that can be checked without a model.
///
/// `kinds` are the kinds the router knows and `staff` the profiles on the
/// payroll. Anything else in a unit is a problem.
pub fn validate(order: &WorkOrder, kinds: &[String], staff: &crate::staff::Staff) -> Report {
    let mut report = Report::default();
    let mut problem = |unit: Option<String>, text: String| report.problems.push(Problem { unit, text });
    let mut warning = |unit: Option<String>, text: String| report.warnings.push(Problem { unit, text });

    if order.goal.trim().is_empty() {
        problem(None, "The order has no goal".into());
    }
    if order.units.is_empty() {
        problem(None, "The order has no units".into());
    }
    let ceiling = order.ceiling;
    if !(ceiling.credits.is_finite() && ceiling.usd.is_finite() && ceiling.credits >= 0.0 && ceiling.usd >= 0.0) {
        problem(None, "The ceiling is not a number".into());
    }
    if ceiling.credits <= 0.0 && ceiling.usd <= 0.0 {
        problem(None, "The ceiling is zero, so nothing could run".into());
    }

    for (index, unit) in order.units.iter().enumerate() {
        let id = Some(unit.id.clone());
        if !unit_id_ok(&unit.id) {
            problem(id.clone(), "The id is not lower case letters, digits, and dashes".into());
        }
        if order.units[..index].iter().any(|other| other.id == unit.id) {
            problem(id.clone(), "Two units share this id".into());
        }
        if unit.title.trim().is_empty() {
            problem(id.clone(), "No title".into());
        }
        if unit.outcome.trim().is_empty() {
            problem(id.clone(), "No outcome".into());
        }
        match &unit.check {
            Check::Command { argv, cwd } => {
                if argv.is_empty() || argv[0].trim().is_empty() {
                    problem(id.clone(), "A command check with no command".into());
                }
                if cwd.contains("..") || cwd.starts_with('/') {
                    problem(id.clone(), "The check's cwd is outside the project".into());
                }
            }
            Check::Judge { criterion } => {
                if criterion.trim().is_empty() {
                    problem(id.clone(), "A judged check with no criterion".into());
                } else {
                    warning(id.clone(), "The check is a judgment. Chuma proposes a command to replace it".into());
                }
            }
        }
        for file in &unit.files {
            if file.starts_with('/') || file.split('/').any(|part| part == "..") {
                problem(id.clone(), format!("{file} is outside the project"));
            }
        }
        if unit.context.max_tokens == 0 || unit.context.max_tokens > 8_000 {
            problem(id.clone(), "The context token ceiling must be from 1 to 8000".into());
        }
        for path in unit.context.pieces.iter().chain(&unit.context.skills).chain(&unit.context.files) {
            if path.starts_with('/') || path.split('/').any(|part| part == "..") {
                problem(id.clone(), format!("Context path {path} is outside its root"));
            }
        }
        for dependency in &unit.context.dependencies {
            if !unit.depends_on.contains(dependency) {
                problem(id.clone(), format!("Context dependency {dependency} is not in depends_on"));
            }
        }
        if !kinds.iter().any(|kind| kind == &unit.kind) {
            problem(id.clone(), format!("{} is not a kind the router knows", unit.kind));
        }
        if !(0.0..=1.0).contains(&unit.persona) {
            problem(id.clone(), "The persona weight is not between 0.0 and 1.0".into());
        }
        if staff.get(&unit.lead).is_none() {
            problem(id.clone(), format!("{} is not on the payroll, so nobody accepts this unit", unit.lead));
        }
        if unit.polish && staff.role("qa").is_none() {
            problem(id.clone(), "It is marked polish and no active profile has role qa".into());
        }
        if unit.sensitive && staff.role("security").is_none() {
            problem(id.clone(), "It is marked sensitive and no active profile has role security".into());
        }
        for dep in &unit.depends_on {
            if dep == &unit.id {
                problem(id.clone(), "It depends on itself".into());
            } else if order.unit(dep).is_none() {
                problem(id.clone(), format!("It depends on {dep}, which is not in the order"));
            }
        }
    }

    // A cycle is a unit that can never start. Walk the waves and see who is left.
    let started: Vec<&str> = order.waves().into_iter().flatten().map(|index| order.units[index].id.as_str()).collect();
    for unit in &order.units {
        let orphan = unit.depends_on.iter().any(|dep| order.unit(dep).is_none());
        if !started.contains(&unit.id.as_str()) && !orphan {
            problem(Some(unit.id.clone()), "It can never start. It is in a dependency cycle or waits on one".into());
        }
    }
    report
}

/// Where a unit stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Pending,
    Running,
    /// The contractor stopped and the check did not pass.
    Failed,
    /// Waiting on its lead.
    Review,
    Accepted,
    /// A reviewer found something. It runs again with the finding on its card.
    Reopened,
    Stopped,
    Merged,
    Skipped,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            State::Pending => "pending",
            State::Running => "running",
            State::Failed => "check failed",
            State::Review => "in review",
            State::Accepted => "accepted",
            State::Reopened => "reopened",
            State::Stopped => "stopped",
            State::Merged => "merged",
            State::Skipped => "skipped",
        }
    }
}

/// What has happened to one unit so far.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub state: State,
    #[serde(default)]
    pub contractor: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub estimate: Option<Charge>,
    #[serde(default)]
    pub spent: Charge,
    /// Attempts so far. A reopened unit goes again, up to the limit.
    #[serde(default)]
    pub attempts: u8,
    /// Model turns this unit has taken, its gates included.
    #[serde(default)]
    pub turns: u32,
    /// Waste flags the harness raised on this unit.
    #[serde(default)]
    pub flags: Vec<String>,
    /// Gates this unit already passed.
    #[serde(default)]
    pub cleared: Vec<Stage>,
    /// The commit this unit's branch was cut from.
    #[serde(default)]
    pub cut_from: Option<String>,
    /// Tokens every run on this unit used, its gates included.
    #[serde(default)]
    pub usage: crate::event::Usage,
    /// Why it stands where it does. A review finding, an exit code, a stop.
    #[serde(default)]
    pub note: Option<String>,
}

impl Default for Progress {
    fn default() -> Progress {
        Progress { state: State::Pending, contractor: None, model: None, effort: None, estimate: None, spent: Charge::default(), attempts: 0, turns: 0, flags: Vec::new(), cleared: Vec::new(), cut_from: None, usage: Default::default(), note: None }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Chuma wrote it and nobody has priced it finally.
    #[default]
    Draft,
    /// Waiting on the boss.
    Waiting,
    Approved,
    Running,
    Done,
    /// A ceiling or a stop rule ended it.
    Stopped,
}

/// The order and everything that has happened to it. One snapshot on the bus
/// whenever anything changes, and the latest one is the truth.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub order: WorkOrder,
    pub progress: Vec<Progress>,
    pub status: Status,
    /// The report that ships with a finished order.
    #[serde(default)]
    pub report: Option<String>,
    /// What the whole order was estimated to cost, gates included. Set when it is priced.
    #[serde(default)]
    pub estimated: Charge,
}

impl Plan {
    pub fn new(order: WorkOrder, status: Status) -> Plan {
        let progress = order.units.iter().map(|_| Progress::default()).collect();
        Plan { order, progress, status, report: None, estimated: Charge::default() }
    }

    pub fn index(&self, id: &str) -> Option<usize> {
        self.order.units.iter().position(|unit| unit.id == id)
    }

    /// Everything the units have spent.
    pub fn spent(&self) -> Charge {
        self.progress.iter().fold(Charge::default(), |sum, p| sum + p.spent)
    }

    /// What one unit is estimated to cost with all of its gates.
    pub fn estimate(&self, id: &str, lines: &[Priced]) -> Charge {
        lines.iter().filter(|line| line.unit == id).fold(Charge::default(), |sum, line| sum + line.pick.charge)
    }

    /// What every line is estimated to cost.
    pub fn total(lines: &[Priced]) -> Charge {
        lines.iter().fold(Charge::default(), |sum, line| sum + line.pick.charge)
    }

    /// Write each unit's estimate, and the whole order's.
    pub fn price_from(&mut self, lines: &[Priced]) {
        let of = |id: &str| lines.iter().filter(|line| line.unit == id).fold(Charge::default(), |sum, line| sum + line.pick.charge);
        for (unit, progress) in self.order.units.iter().zip(&mut self.progress) {
            progress.estimate = Some(of(&unit.id));
        }
        self.estimated = Self::total(lines);
    }

    /// Model turns the whole order has taken so far.
    pub fn turns(&self) -> u32 {
        self.progress.iter().map(|p| p.turns).sum()
    }

    /// Units with every dependency accepted, that are not running or finished.
    pub fn ready(&self) -> Vec<usize> {
        (0..self.order.units.len())
            .filter(|index| self.progress[*index].state == State::Pending)
            .filter(|index| {
                self.order.units[*index].depends_on.iter().all(|dep| {
                    self.index(dep).is_some_and(|at| matches!(self.progress[at].state, State::Accepted | State::Merged))
                })
            })
            .collect()
    }

    /// Verified units whose dependencies are merged or accepted, oldest wave first.
    pub fn mergeable(&self) -> Vec<usize> {
        let mut out = Vec::new();
        for wave in self.order.waves() {
            for index in wave {
                if self.progress[index].state == State::Accepted
                    && self.order.units[index].depends_on.iter().all(|dep| self.index(dep).is_some_and(|at| self.progress[at].state == State::Merged))
                {
                    out.push(index);
                }
            }
        }
        out
    }

    pub fn counts(&self) -> [usize; 9] {
        let mut counts = [0usize; 9];
        for progress in &self.progress {
            counts[match progress.state {
                State::Pending => 0,
                State::Running => 1,
                State::Failed => 2,
                State::Review => 3,
                State::Accepted => 4,
                State::Reopened => 5,
                State::Stopped => 6,
                State::Merged => 7,
                State::Skipped => 8,
            }] += 1;
        }
        counts
    }

    /// True when nothing is left that could still move on its own.
    pub fn settled(&self) -> bool {
        self.progress.iter().all(|p| matches!(p.state, State::Accepted | State::Merged | State::Failed | State::Stopped | State::Skipped))
            || (self.ready().is_empty() && !self.progress.iter().any(|p| matches!(p.state, State::Running | State::Review | State::Reopened)))
    }
}

/// How many times one unit runs before the loop is named.
pub const MAX_ATTEMPTS: u8 = 2;

/// The card a contractor receives. Fresh context, so it says everything.
pub fn card(unit: &Unit, goal: &str, finding: Option<&str>) -> String {
    let mut text = format!(
        "Unit {}: {}\nGoal of the whole order: {goal}\n\nOutcome: {}\nCheck: {}\n",
        unit.id,
        unit.title,
        unit.outcome,
        unit.check.text()
    );
    if unit.files.is_empty() {
        text.push_str("Files: the whole project.\n");
    } else {
        text.push_str(&format!("Files, and nothing else: {}\n", unit.files.join(", ")));
    }
    if !unit.depends_on.is_empty() {
        text.push_str(&format!("Done before this one: {}\n", unit.depends_on.join(", ")));
    }
    text.push_str("\nRun the check yourself before you say you are done. A question the card cannot answer goes to the question tool with the default you will use, and you carry on with that default. Out of scope means stop and say so. A command the policy refuses stays refused, so carry on with what you can run.\n");
    text.push_str("\nYour working tree already holds everything from the units done before this one. Stay in it. Do not read the git history, other branches, or anything outside it.\n");
    // One line, and only when there is one. The foreman's journal collects them.
    text.push_str("\nIf a step of this unit could have been a script, or the card left you guessing, end with one line that starts with NOTES: and says what. A unit that ran clean ends without one.\n");
    if let Some(finding) = finding {
        text.push_str(&format!("\nA reviewer reopened this unit with this finding. Fix it, then run the check again.\n{finding}\n"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(id: &str, deps: &[&str]) -> Unit {
        Unit {
            id: id.into(),
            title: format!("Do {id}"),
            outcome: format!("{id} works"),
            check: Check::Command { argv: vec!["cargo".into(), "test".into()], cwd: ".".into() },
            files: vec![],
            depends_on: deps.iter().map(|d| d.to_string()).collect(),
            kind: "code".into(),
            size: Size::M,
            persona: 0.0,
            lead: "chuma".into(),
            polish: false,
            sensitive: false,
            context: Default::default(),
        }
    }

    fn an_order(units: Vec<Unit>) -> WorkOrder {
        WorkOrder { goal: "Ship it".into(), units, ceiling: Ceiling { credits: 500.0, usd: 0.0, turns: 0, minutes: 0 }, merge: Merge::Ask, risks: vec![] }
    }

    fn kinds() -> Vec<String> {
        ["code", "test", "review", "design"].iter().map(|k| k.to_string()).collect()
    }

    fn staff() -> crate::staff::Staff {
        crate::staff::tests::fixture()
    }

    #[test]
    fn a_clean_order_passes_with_its_waves() {
        let order = an_order(vec![unit("a", &[]), unit("b", &["a"]), unit("c", &["a"]), unit("d", &["b", "c"])]);
        let report = validate(&order, &kinds(), &staff());
        assert!(report.is_clear(), "{report:?}");
        assert_eq!(order.waves(), vec![vec![0], vec![1, 2], vec![3]], "b and c never wait on each other");
    }

    #[test]
    fn a_cycle_a_missing_dependency_and_a_missing_check_are_problems() {
        let order = an_order(vec![unit("a", &["b"]), unit("b", &["a"])]);
        let report = validate(&order, &kinds(), &staff());
        assert_eq!(report.problems.len(), 2, "both units are in the cycle. {report:?}");

        let order = an_order(vec![unit("a", &["ghost"])]);
        assert!(validate(&order, &kinds(), &staff()).problems.iter().any(|p| p.text.contains("ghost")));

        let mut judged = unit("a", &[]);
        judged.check = Check::Command { argv: vec![], cwd: ".".into() };
        let report = validate(&an_order(vec![judged]), &kinds(), &staff());
        assert!(report.problems.iter().any(|p| p.text.contains("no command")));

        let mut opinion = unit("a", &[]);
        opinion.check = Check::Judge { criterion: "It reads well".into() };
        let report = validate(&an_order(vec![opinion]), &kinds(), &staff());
        assert!(report.is_clear(), "a judgment is allowed");
        assert_eq!(report.warnings.len(), 1, "and flagged. {report:?}");
    }

    #[test]
    fn an_unknown_lead_or_kind_and_a_bad_id_are_problems() {
        let mut odd = unit("A_1", &[]);
        odd.lead = "nobody".into();
        odd.kind = "vibes".into();
        odd.persona = 1.5;
        let report = validate(&an_order(vec![odd]), &kinds(), &staff());
        assert_eq!(report.problems.len(), 4, "{report:?}");
    }

    #[test]
    fn an_order_needs_a_goal_units_and_a_ceiling() {
        let empty = WorkOrder { goal: " ".into(), units: vec![], ceiling: Ceiling::default(), merge: Merge::Ask, risks: vec![] };
        let report = validate(&empty, &kinds(), &staff());
        assert_eq!(report.problems.len(), 3, "{report:?}");
        let mut escape = unit("a", &[]);
        escape.files = vec!["../elsewhere/x".into()];
        assert!(validate(&an_order(vec![escape]), &kinds(), &staff()).problems.iter().any(|p| p.text.contains("outside the project")));
    }

    #[test]
    fn a_plan_knows_what_is_ready_and_what_can_merge() {
        let order = an_order(vec![unit("a", &[]), unit("b", &["a"]), unit("c", &[])]);
        let mut plan = Plan::new(order, Status::Approved);
        assert_eq!(plan.ready(), vec![0, 2]);
        plan.progress[0].state = State::Accepted;
        assert_eq!(plan.ready(), vec![1, 2], "b waits for a, c never did");
        assert_eq!(plan.mergeable(), vec![0], "only what was accepted");
        plan.progress[2].state = State::Accepted;
        assert_eq!(plan.mergeable(), vec![0, 2]);
        plan.progress[0].state = State::Merged;
        plan.progress[2].state = State::Merged;
        plan.progress[1].state = State::Running;
        assert!(!plan.settled(), "something is still running");
        plan.progress[1].state = State::Accepted;
        assert_eq!(plan.mergeable(), vec![1]);
        plan.progress[1].state = State::Merged;
        assert!(plan.settled(), "merged, accepted, failed, and stopped are the only ways to be finished");
        assert_eq!(plan.spent(), Charge::default());
    }

    #[test]
    fn a_card_says_everything_a_fresh_context_needs() {
        let text = card(&unit("parse", &["lex"]), "A parser", Some("It panics on empty input"));
        assert!(text.contains("Unit parse: Do parse"));
        assert!(text.contains("cargo test"));
        assert!(text.contains("Done before this one: lex"));
        assert!(text.contains("It panics on empty input"));
        assert!(text.contains("goes to the question tool with the default"), "a contractor learns how to raise a question");
        assert!(text.contains("starts with NOTES:"), "and how to leave one line of friction for the foreman");
        assert_eq!(Check::Judge { criterion: "reads well".into() }.text(), "reads well");
        assert!(Check::Command { argv: vec!["echo".into(), "a b".into()], cwd: "src".into() }.text().contains(r#"(in src) echo "a b""#));
    }

    #[test]
    fn an_order_round_trips_through_json() {
        let order = an_order(vec![unit("a", &[])]);
        let json = serde_json::to_string(&order).unwrap();
        let back: WorkOrder = serde_json::from_str(&json).unwrap();
        assert_eq!(back, order);
        let old = serde_json::json!({"goal": "g", "units": [], "ceiling": {"credits": 1.0, "usd": 0.0}});
        let back: WorkOrder = serde_json::from_value(old).unwrap();
        assert_eq!(back.merge, Merge::Ask, "a missing merge field is the careful one");
    }
}

//! The model. Two halves.
//!
//! [`Live`] is everything the stream may append to. [`Boss`] is everything only
//! a key may change. The reducer takes `&mut Live` and cannot reach the other
//! half, so hands off the keyboard holds by construction and not by care.
//! [shelf: sweaty-shop/manual/views-and-hotkeys]

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use sweatshop_core::event::{AgentId, Charge, Event};
use sweatshop_core::planning::{Goal, Intake, Proposal};
use sweatshop_core::tools::HISTORY_BYTES;
use sweatshop_core::workorder::{Plan, Status as OrderStatus};

/// The merge mode, in a word.
pub(crate) fn merge_word(mode: sweatshop_core::workorder::Merge) -> &'static str {
    match mode {
        sweatshop_core::workorder::Merge::Ask => "merge is ask. The boss brings units back with m",
        sweatshop_core::workorder::Merge::Auto => "merge is auto. It comes back when its gates pass",
        sweatshop_core::workorder::Merge::Never => "merge is never. Branches stay where they are",
    }
}

use crate::composer::Composer;
use crate::keymap::{Action, Keymap, Match, Section};
use crate::keys::{Input, Key};
use crate::wrap::Wrapped;

/// How long a partly typed chord waits for its next key.
pub const CHORD_MS: u64 = 300;
/// The reasoning column keeps this much of the stream.
const REASONING_CHARS: usize = 16_000;
/// A notice stays this long, longer when it has many lines.
pub const NOTICE_MS: u64 = 4_000;
/// How long a landed block keeps its flash. The theme names the real number.
pub const FLASH_MS: u64 = 800;
/// Fresh stream characters are dated in steps this wide.
const MARK_MS: u64 = 25;
/// Only this much of a reply on its way in is wrapped on a draw.
const LIVE_WINDOW: usize = 6_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Insert,
    Command,
}

impl Mode {
    pub fn word(self) -> &'static str {
        match self {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Command => "COMMAND",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Desk,
    Catwalk,
    Micromanage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Transcript,
    Composer,
    Floor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentState {
    Idle,
    Running,
    NeedsYou,
    /// Working, and it raised a question on the way. It went on with its default.
    Asking,
    Stalled,
    Benched,
    Done,
}

impl AgentState {
    /// Every state has a word. Color is never the only signal.
    pub fn word(self) -> &'static str {
        match self {
            AgentState::Idle => "idle",
            AgentState::Running => "running",
            AgentState::NeedsYou => "needs you",
            AgentState::Asking => "asking",
            AgentState::Stalled => "stalled",
            AgentState::Benched => "benched",
            AgentState::Done => "done",
        }
    }

    /// Lower sorts first. Trouble goes to the top of the Shop Floor.
    pub fn rank(self) -> u8 {
        match self {
            AgentState::NeedsYou => 0,
            AgentState::Asking => 1,
            AgentState::Stalled => 2,
            AgentState::Running => 3,
            AgentState::Benched => 4,
            AgentState::Idle => 5,
            AgentState::Done => 6,
        }
    }

    /// These move, so the clock runs while any agent is in one.
    pub fn animates(self) -> bool {
        matches!(self, AgentState::Running | AgentState::NeedsYou | AgentState::Asking | AgentState::Stalled)
    }

    /// The run has not ended. A question rides on top of the work.
    pub fn working(self) -> bool {
        matches!(self, AgentState::Running | AgentState::Asking)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    User { id: String, text: String },
    Assistant { text: String, done: bool },
    Tool { tool: String, ok: bool, summary: String },
    File { path: String, added: u64, removed: u64 },
    SignOff { id: String, title: String, detail: String, resolved: Option<bool> },
    /// A question the agent raised, and the default it went on with.
    Question { ask: String, default: String },
    Note { text: String },
}

/// The last change an agent made, and when. The diff pane and its flash read this.
#[derive(Clone, Debug)]
pub struct Patch {
    pub path: String,
    pub patch: String,
    pub added: u64,
    pub removed: u64,
    pub at: Instant,
}

pub struct Thread {
    pub agent: AgentId,
    pub name: String,
    pub model: String,
    pub effort: String,
    pub persona: f64,
    pub state: AgentState,
    pub blocks: Vec<Block>,
    /// The reply on its way in. It becomes a block when the Assistant event lands.
    pub live_text: String,
    pub reasoning: String,
    /// The one line that says what the agent is doing right now.
    pub now: String,
    pub spent: Charge,
    pub turns: u32,
    pub started: Option<Instant>,
    pub last_beat: Instant,
    pub patch: Option<Patch>,
    pub flags: Vec<String>,
    /// True once the agent has ever run. Idle threads with no work get no tile.
    pub has_work: bool,
    /// Input tokens of the last model call. What the provider metered, not an estimate.
    pub context: u64,
    /// When each block landed, beside `blocks`. Drives the flash.
    pub times: Vec<Instant>,
    /// Where the stream added characters, and when. The newest ones invert.
    pub marks: VecDeque<(usize, Instant)>,
    /// Wrapped lines of landed blocks, per width. A landed block never changes.
    pub cache: Vec<Option<(u16, Wrapped)>>,
}

impl Thread {
    pub fn new(agent: AgentId, name: &str, model: &str, effort: &str, now: Instant) -> Thread {
        Thread {
            agent,
            name: name.to_string(),
            model: model.to_string(),
            effort: effort.to_string(),
            persona: 0.0,
            state: AgentState::Idle,
            blocks: Vec::new(),
            live_text: String::new(),
            reasoning: String::new(),
            now: String::new(),
            spent: Charge::default(),
            turns: 0,
            started: None,
            last_beat: now,
            patch: None,
            flags: Vec::new(),
            has_work: false,
            context: 0,
            times: Vec::new(),
            marks: VecDeque::new(),
            cache: Vec::new(),
        }
    }

    pub fn elapsed(&self, now: Instant) -> Duration {
        self.started.map(|s| now.saturating_duration_since(s)).unwrap_or_default()
    }

    pub fn is_busy(&self) -> bool {
        self.state.working() || self.state == AgentState::NeedsYou
    }

    /// Where the display of a reply on its way in starts. Only the tail is ever
    /// wrapped on a draw, so a long stream costs the same as a short one. The
    /// block that lands holds the whole reply.
    pub fn live_from(&self) -> usize {
        let len = self.live_text.len();
        if len <= LIVE_WINDOW {
            return 0;
        }
        let mut cut = len - LIVE_WINDOW;
        while !self.live_text.is_char_boundary(cut) {
            cut += 1;
        }
        // A row after a hard break wraps on its own, so the tail wraps true.
        if let Some(at) = self.live_text[..cut].rfind('\n') {
            return at + 1;
        }
        // No break nearby. Start on a word so none is cut in half.
        match self.live_text[cut..].find(' ') {
            Some(at) if at < 400 => cut + at + 1,
            _ => cut,
        }
    }

    /// How far past its turn estimate this run is. Orange past it, red well past.
    /// With no work order the estimate is two thirds of the turn cap.
    pub fn turn_heat(&self, cap: u32) -> Heat {
        if self.turns == 0 || cap == 0 {
            return Heat::Plain;
        }
        let ratio = self.turns as f64 / (cap as f64 * 2.0 / 3.0);
        if ratio >= 1.5 { Heat::Hot } else if ratio >= 1.0 { Heat::Warm } else { Heat::Plain }
    }
}

/// How far a run has outrun its estimate. Color on top of the number, never instead of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heat {
    Plain,
    Warm,
    Hot,
}

/// What the paged popup holds. The hotkeys or the commands. Both come from
/// data, so neither can drift from what the keys do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sheet {
    Hotkeys,
    Commands,
}

/// A sign-off waiting for the boss.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignOffItem {
    pub id: String,
    pub agent: AgentId,
    pub tool: String,
    pub title: String,
    pub detail: String,
}

/// Lists the boss picks from. The runtime fills them in.
#[derive(Clone, Debug, Default)]
pub struct Info {
    pub models: Vec<(String, Vec<String>)>,
    pub staff: Vec<(String, String, String)>,
    pub shifts: Vec<(String, String)>,
    /// The folder the shop is working in. Named on an empty desk.
    pub project: String,
    /// Every key the Shop can take, and whether it is set.
    pub keys: Vec<KeyRow>,
    /// What the boss may change while the Shop is open.
    pub settings: Vec<SettingRow>,
}

/// One API key in the settings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeyRow {
    pub label: String,
    pub env: String,
    pub source: sweatshop_core::secrets::Source,
}

/// One setting in the popup.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SettingRow {
    pub key: String,
    pub name: String,
    pub value: String,
    pub what: String,
}

/// A key being swapped, or a setting being typed. The text lives here and
/// nowhere else. It is never shown, saved, logged, or written to a shift.
#[derive(Clone, Debug, PartialEq)]
pub struct EditBox {
    /// The env var for a key, or the setting's name.
    pub name: String,
    /// True for a key. Every character is a dot on screen.
    pub key: bool,
    pub buffer: Composer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RaisedQuestion {
    pub id: String,
    pub agent: AgentId,
    pub ask: String,
    pub default: String,
    pub answer: Option<String>,
    pub source: Option<String>,
    pub resolved_at: Option<String>,
}

/// Everything the stream is allowed to append to.
pub struct Live {
    pub threads: Vec<Thread>,
    pub questions: Vec<RaisedQuestion>,
    pub tray: Vec<SignOffItem>,
    pub notice: Option<(String, Instant)>,
    pub info: Info,
    pub shift: String,
    pub private: bool,
    /// When the last block landed anywhere. Drives the flash.
    pub landed: Option<Instant>,
    /// Chuma's last read of a brief, its questions and his defaults.
    pub intake: Option<Intake>,
    /// A plan priced and waiting on the boss.
    pub proposal: Option<Proposal>,
    /// An approved order and everything that has happened to it.
    pub plan: Option<Plan>,
    pub goal: Option<Goal>,
}

impl Live {
    pub fn thread(&self, agent: &AgentId) -> Option<&Thread> {
        self.threads.iter().find(|t| t.agent == *agent)
    }

    fn thread_mut(&mut self, agent: &AgentId, model: &str, now: Instant) -> &mut Thread {
        if !self.threads.iter().any(|t| t.agent == *agent) {
            self.threads.push(Thread::new(agent.clone(), &shown_name(agent), model, "high", now));
        }
        let index = self.threads.iter().position(|t| t.agent == *agent).unwrap_or(0);
        &mut self.threads[index]
    }

    pub fn total(&self) -> Charge {
        self.threads.iter().fold(Charge::default(), |sum, t| sum + t.spent)
    }

    pub fn anyone_busy(&self) -> bool {
        self.threads.iter().any(Thread::is_busy)
    }

    pub fn unresolved_questions(&self) -> impl Iterator<Item = &RaisedQuestion> {
        self.questions.iter().filter(|question| question.answer.is_none())
    }

    pub fn animating(&self, now: Instant) -> bool {
        let fresh = self.landed.is_some_and(|at| now < at + Duration::from_millis(FLASH_MS));
        fresh
            || self.threads.iter().any(|t| {
                t.state.animates() || t.patch.as_ref().is_some_and(|p| now < p.at + Duration::from_millis(FLASH_MS))
            })
    }

    /// The threads the Shop Floor lists, in the order it lists them.
    pub fn floor_rows(&self) -> Vec<usize> {
        self.floor()
    }

    /// The Shop Floor rows, trouble first, then by state, then by name.
    pub fn floor(&self) -> Vec<usize> {
        let mut rows: Vec<usize> = (0..self.threads.len()).collect();
        rows.sort_by(|a, b| {
            let (a, b) = (&self.threads[*a], &self.threads[*b]);
            a.state.rank().cmp(&b.state.rank()).then_with(|| a.name.cmp(&b.name))
        });
        rows
    }
}

/// The reducer. It can append to the transcript, the Shop Floor, and the tray.
/// That is all it can reach.
pub fn reduce(live: &mut Live, event: &Event, now: Instant) {
    match event {
        Event::User { id, agent, text, shown } => {
            let thread = live.thread_mut(agent, "", now);
            // The same message may come round again on a replay. Its id says so.
            if !thread.blocks.iter().any(|b| matches!(b, Block::User { id: seen, .. } if seen == id)) {
                // A prompt the harness wrote shows its one-line name, and not its schema.
                push_block(thread, Block::User { id: id.clone(), text: shown.as_deref().map_or_else(|| display(text), clean_line) }, now);
            }
        }
        Event::Assistant { agent, model, reasoning, text, tool_calls, stop, .. } => {
            let thread = live.thread_mut(agent, model, now);
            if !reasoning.is_empty() && !thread.reasoning.ends_with(reasoning.as_str()) {
                push_reasoning(thread, reasoning);
            }
            if thread.live_text != *text {
                thread.live_text = text.clone();
            }
            if !text.is_empty() {
                let text = std::mem::take(&mut thread.live_text);
                push_block(thread, Block::Assistant { text, done: true }, now);
            } else {
                thread.live_text.clear();
            }
            // The authoritative text replaced the stream. Its dates mean nothing now.
            thread.marks.clear();
            if tool_calls.is_empty() && *stop == sweatshop_core::event::StopReason::Length {
                thread.now = "hit the output cap".into();
            }
        }
        Event::ReasoningDelta { agent, text } => {
            let thread = live.thread_mut(agent, "", now);
            push_reasoning(thread, &tidy(text));
            if thread.now != "thinking" {
                thread.now = "thinking".into();
            }
        }
        Event::TextDelta { agent, text } => {
            let thread = live.thread_mut(agent, "", now);
            if thread.live_text.len() < HISTORY_BYTES * 4 {
                thread.live_text.push_str(&tidy(text));
                mark(thread, now);
                thread.now = "writing".into();
            }
        }
        Event::ToolArgsDelta { agent, text, .. } => {
            let thread = live.thread_mut(agent, "", now);
            thread.now = text.chars().take(80).collect();
        }
        Event::ToolResult { agent, tool, ok, summary, .. } => {
            let thread = live.thread_mut(agent, "", now);
            push_block(thread, Block::Tool { tool: tool.clone(), ok: *ok, summary: summary.clone() }, now);
            thread.now = summary.chars().take(80).collect();
            if !ok {
                set_flag(thread, "tool error", true);
            }
        }
        Event::FileChange { agent, path, patch, added, removed, .. } => {
            let thread = live.thread_mut(agent, "", now);
            let shown = path.rsplit('/').take(3).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("/");
            push_block(thread, Block::File { path: shown.clone(), added: *added, removed: *removed }, now);
            thread.patch = Some(Patch { path: shown, patch: patch.clone(), added: *added, removed: *removed, at: now });
            thread.now = format!("edited, +{added} -{removed}");
        }
        Event::AgentStarted { agent, model, effort, persona } => {
            let thread = live.thread_mut(agent, model, now);
            thread.state = AgentState::Running;
            thread.started = Some(now);
            thread.last_beat = now;
            thread.model = model.clone();
            if !effort.is_empty() {
                thread.effort = effort.clone();
            }
            thread.persona = *persona;
            thread.has_work = true;
            thread.flags.clear();
        }
        Event::AgentStopped { agent, reason } => {
            let unresolved = live.unresolved_questions().filter(|question| question.agent == *agent).count();
            let thread = live.thread_mut(agent, "", now);
            thread.state = stopped_state(reason);
            // A clean finish needs no reason. Anything else says why it stopped.
            thread.now = if unresolved > 0 {
                format!("finished. {unresolved} question{} unresolved", if unresolved == 1 { "" } else { "s" })
            } else if reason == "done" {
                "finished. Its reply is on the desk".into()
            } else {
                reason.chars().take(80).collect()
            };
            if reason != "done" {
                push_block(thread, Block::Note { text: format!("stopped. {reason}") }, now);
            }
            if !thread.live_text.is_empty() {
                let text = std::mem::take(&mut thread.live_text);
                push_block(thread, Block::Assistant { text, done: false }, now);
            }
            thread.marks.clear();
        }
        Event::SignOff { id, agent, tool, title, detail } => {
            let thread = live.thread_mut(agent, "", now);
            thread.state = AgentState::NeedsYou;
            thread.now = format!("needs you. {title}");
            push_block(thread, Block::SignOff { id: id.clone(), title: title.clone(), detail: detail.clone(), resolved: None }, now);
            if !live.tray.iter().any(|s| s.id == *id) {
                live.tray.push(SignOffItem { id: id.clone(), agent: agent.clone(), tool: tool.clone(), title: title.clone(), detail: detail.clone() });
            }
        }
        Event::Question { id, agent, ask, default } => {
            if !live.questions.iter().any(|question| question.id == *id) {
                live.questions.push(RaisedQuestion { id: id.clone(), agent: agent.clone(), ask: ask.clone(), default: default.clone(), answer: None, source: None, resolved_at: None });
            }
            set_flag(live.thread_mut(agent, "", now), "question", true);
            let thread = live.thread_mut(agent, "", now);
            // The question rides on top of the work. A run that already ended stays as it stopped.
            if thread.state.working() {
                thread.state = AgentState::Asking;
            }
            thread.now = format!("asking. {}", ask.chars().take(71).collect::<String>());
            push_block(thread, Block::Question { ask: ask.clone(), default: default.clone() }, now);
        }
        Event::QuestionResolved { id, answer, source, at } => {
            let agent = live.questions.iter_mut().find(|question| question.id == *id).map(|question| {
                question.answer = Some(answer.clone());
                question.source = Some(source.clone());
                question.resolved_at = Some(at.clone());
                question.agent.clone()
            });
            if let Some(agent) = agent {
                if !live.unresolved_questions().any(|question| question.agent == agent) {
                    set_flag(live.thread_mut(&agent, "", now), "question", false);
                }
                let thread = live.thread_mut(&agent, "", now);
                push_block(thread, Block::Note { text: format!("question {id} resolved by {source}. {answer}") }, now);
            }
        }
        Event::SignOffResolved { id, approved } => {
            live.tray.retain(|s| s.id != *id);
            for thread in &mut live.threads {
                for block in &mut thread.blocks {
                    if let Block::SignOff { id: block_id, resolved, .. } = block {
                        if block_id == id {
                            *resolved = Some(*approved);
                        }
                    }
                }
                if thread.state == AgentState::NeedsYou {
                    thread.state = AgentState::Running;
                    thread.now = if *approved { "gate opened, back to work".into() } else { "gate stayed closed".into() };
                }
            }
        }
        Event::Usage { agent, charge, usage, effort, .. } => {
            let thread = live.thread_mut(agent, "", now);
            thread.spent += *charge;
            thread.turns += 1;
            thread.context = usage.input;
            if !effort.is_empty() {
                thread.effort = effort.clone();
            }
        }
        Event::Heartbeat { agent } => {
            let thread = live.thread_mut(agent, "", now);
            thread.last_beat = now;
        }
        Event::Flag { agent, flag, on } => {
            let thread = live.thread_mut(agent, "", now);
            set_flag(thread, flag, *on);
        }
        Event::Notice { text } => live.notice = Some((text.clone(), now)),
        // The latest snapshot of each is the truth, and it lands in the live half.
        Event::Intake { json } => {
            if let Ok(intake) = serde_json::from_value::<Intake>(json.clone()) {
                live.intake = Some(intake);
            }
        }
        Event::WorkOrder { json } => {
            if let Ok(proposal) = serde_json::from_value::<Proposal>(json.clone()) {
                if proposal.plan.status == OrderStatus::Waiting {
                    live.proposal = Some(proposal);
                } else {
                    live.proposal = None;
                    live.plan = Some(proposal.plan);
                }
            } else if let Ok(plan) = serde_json::from_value::<Plan>(json.clone()) {
                // Once an order runs, nothing is waiting any more.
                if plan.status != OrderStatus::Waiting {
                    live.proposal = None;
                }
                live.plan = Some(plan);
            }
        }
        Event::Goal { json } => {
            live.goal = serde_json::from_value::<Goal>(json.clone()).ok();
        }
        Event::Jev { .. } | Event::Idle => {}
    }
}

fn set_flag(thread: &mut Thread, flag: &str, on: bool) {
    thread.flags.retain(|f| f != flag);
    if on {
        thread.flags.push(flag.to_string());
    }
}

/// How a stopped agent sits on the floor. A clean finish and a stop by the
/// boss are calm. Anything else is a stop rule firing, and that is trouble.
fn stopped_state(reason: &str) -> AgentState {
    match reason {
        "done" | "stopped by the boss" => AgentState::Done,
        other => {
            let quiet = ["interrupted", "has a balance", "is not in models.toml", "no key", "has no model", "Not run"];
            if quiet.iter().any(|known| other.contains(known)) {
                AgentState::Done
            } else {
                AgentState::Stalled
            }
        }
    }
}

/// A block lands. Its lines are wrapped on the next draw and stay wrapped.
fn push_block(thread: &mut Thread, block: Block, now: Instant) {
    thread.blocks.push(block);
    thread.times.push(now);
    thread.cache.push(None);
}

/// Date the characters that just arrived. One date per step, so a long stream
/// holds a short list and never a date per character.
fn mark(thread: &mut Thread, now: Instant) {
    if thread.marks.back().is_some_and(|(_, at)| now.duration_since(*at).as_millis() < MARK_MS as u128) {
        return;
    }
    thread.marks.push_back((thread.live_text.len(), now));
    while thread
        .marks
        .front()
        .is_some_and(|(_, at)| now.duration_since(*at) > Duration::from_millis(2 * FLASH_MS))
    {
        thread.marks.pop_front();
    }
}

/// A stream can hand back anything. A control character never reaches a row.
fn tidy(text: &str) -> String {
    text.chars().map(|c| if c == '\t' { ' ' } else if c.is_control() && c != '\n' { ' ' } else { c }).collect()
}

/// How an agent is named on screen. A contractor badge reads uppercase.
fn shown_name(agent: &AgentId) -> String {
    match agent.0.strip_prefix("c-") {
        Some(number) if number.chars().all(|c| c.is_ascii_digit()) => format!("C-{number}"),
        _ => agent.0.clone(),
    }
}

fn push_reasoning(thread: &mut Thread, text: &str) {
    thread.reasoning.push_str(text);
    if thread.reasoning.len() > REASONING_CHARS {
        let cut = thread.reasoning.len() - REASONING_CHARS;
        let safe = thread.reasoning.char_indices().find(|(i, _)| *i >= cut).map(|(i, _)| i).unwrap_or(cut);
        thread.reasoning.drain(..safe);
    }
}

/// A line a model or a file gave. No control character reaches a row.
fn clean_line(text: &str) -> String {
    text.chars().map(|c| if c.is_control() && c != '\n' { ' ' } else { c }).collect()
}

/// What the boss typed, without the index and shelf sections that rode along.
fn display(context: &str) -> String {
    match context.find("\n\n## ") {
        Some(at) => context[..at].to_string(),
        None => context.to_string(),
    }
}

/// Everything only a key may change.
pub struct Boss {
    pub mode: Mode,
    pub view: View,
    /// Where Esc climbs back to.
    pub trail: Vec<View>,
    pub focus: Focus,
    pub composer: Composer,
    pub command: Composer,
    pub command_history: Vec<String>,
    pub history_at: usize,
    pub keymap: Keymap,
    pub pending: Vec<Key>,
    pub pending_since: Option<Instant>,
    pub hints: Vec<(String, String)>,
    pub floor_open: bool,
    pub floor_cursor: usize,
    pub tray_open: bool,
    pub tray_cursor: usize,
    pub sheet_open: bool,
    pub sheet: Sheet,
    pub sheet_page: usize,
    /// The boss's setting. Every fade becomes a plain step.
    pub reduce_motion: bool,
    /// The turn cap of one run, from the shop file. Turns past two thirds of it run warm.
    pub turn_cap: u32,
    pub picker: Option<Picker>,
    pub prompt: Option<Composer>,
    pub search: Option<String>,
    pub search_hit: usize,
    pub follow: bool,
    pub offset: u16,
    /// The thread the Desk is on.
    pub cursor: usize,
    /// The tile the Catwalk highlights, an index into the tiles on screen.
    pub tile: usize,
    /// The thread Micromanage watches.
    pub watch: usize,
    pub frozen: Option<Instant>,
    pub full_diff: bool,
    pub watch_offset: u16,
    pub themes: (String, String),
    pub order_open: bool,
    pub order_cursor: usize,
    /// Unit ids the boss dropped from a waiting order, and everything that waited on them.
    pub order_out: Vec<String>,
    pub order_report: bool,
    pub clarity_open: bool,
    pub clarity_cursor: usize,
    pub questions_open: bool,
    pub questions_cursor: usize,
    pub question_answer: Option<(String, Composer)>,
    pub settings_open: bool,
    pub settings_cursor: usize,
    pub settings_edit: Option<EditBox>,
    /// A note the boss is writing to send a plan back.
    pub note: Option<Composer>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Agent,
    Model,
    Shift,
}

pub struct Picker {
    pub kind: Pick,
    pub buffer: Composer,
    pub selected: usize,
    pub items: Vec<(String, String)>,
}

impl Picker {
    pub fn title(&self) -> &'static str {
        match self.kind {
            Pick::Agent => "who to talk to",
            Pick::Model => "model",
            Pick::Shift => "shifts",
        }
    }
}

/// What the model asks the runtime to do. The model does nothing itself.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Send { agent: AgentId, text: String },
    Stop(AgentId),
    StopAll,
    Undo(usize),
    Quit,
    Answer { id: String, approved: bool },
    SaveDraft,
    OpenCheatsheet,
    Yank(String),
    OpenShift(String),
    NewShift,
    ReloadTheme,
    SetPrivate(bool),
    /// Chuma reads a brief. With a goal he keeps going until its check passes.
    StartPlan { brief: String, goal: bool },
    /// The boss answered the questions, or took every default.
    AnswerIntake { text: String },
    ResolveQuestion { id: String, answer: String, source: String },
    ApproveOrder,
    RejectOrder { note: String },
    MergeUnit(usize),
    ResumeSwarm,
    StopSwarm,
    SetKey { name: String, value: String },
    SetSetting { key: String, value: String },
    /// No task owns the order any more. Its check on the goal runs next.
    SwarmGone,
    CheckGoal { argv: Vec<String>, cwd: String },
    GoalChecked(Option<(bool, String)>),
    RecordGoal(Goal),
    NextRound { brief: String, goal: Goal },
}

/// What the last draw saw. Scrolling keys read it to leave follow mode cleanly.
#[derive(Clone, Debug, Default)]
pub struct Viewport {
    pub offset: u16,
    pub height: u16,
    pub total: u16,
    /// Where each transcript block starts, in wrapped lines.
    pub block_lines: Vec<(usize, u16)>,
    /// The wrapped lines that hold the search.
    pub search_lines: Vec<u16>,
    pub tiles: Vec<usize>,
    pub tile_cols: usize,
    pub watch_height: u16,
}

pub struct Model {
    pub boss: Boss,
    pub live: Live,
    pub vp: Viewport,
}

impl Model {
    pub fn new(keymap: Keymap, live: Live, _now: Instant, desk_theme: &str, watch_theme: &str) -> Model {
        let boss = Boss {
            mode: Mode::Normal,
            view: View::Desk,
            trail: Vec::new(),
            focus: Focus::Composer,
            composer: Composer::default(),
            command: Composer::default(),
            command_history: Vec::new(),
            history_at: 0,
            keymap,
            pending: Vec::new(),
            pending_since: None,
            hints: Vec::new(),
            floor_open: true,
            floor_cursor: 0,
            tray_open: false,
            tray_cursor: 0,
            sheet_open: false,
            sheet: Sheet::Hotkeys,
            sheet_page: 0,
            reduce_motion: false,
            turn_cap: 12,
            picker: None,
            prompt: None,
            search: None,
            search_hit: 0,
            follow: true,
            offset: 0,
            cursor: 0,
            tile: 0,
            watch: 0,
            frozen: None,
            full_diff: false,
            watch_offset: 0,
            themes: (desk_theme.to_string(), watch_theme.to_string()),
            order_open: false,
            order_cursor: 0,
            order_out: Vec::new(),
            order_report: false,
            clarity_open: false,
            clarity_cursor: 0,
            questions_open: false,
            questions_cursor: 0,
            question_answer: None,
            settings_open: false,
            settings_cursor: 0,
            settings_edit: None,
            note: None,
        };
        Model { boss, live, vp: Viewport::default() }
    }

    pub fn active(&self) -> Option<&Thread> {
        self.live.threads.get(self.boss.cursor)
    }

    /// The live half of a stream event. Nothing here can reach the boss.
    pub fn reduce(&mut self, event: &Event, now: Instant) {
        reduce(&mut self.live, event, now);
    }

    /// The cheatsheet popup, on its first page.
    pub fn show_cheatsheet(&mut self) {
        self.open_sheet(Sheet::Hotkeys);
    }

    /// A paged popup over the transcript, on its first page.
    pub fn open_sheet(&mut self, sheet: Sheet) {
        self.boss.sheet_open = true;
        self.boss.sheet = sheet;
        self.boss.sheet_page = 0;
    }

    /// The runtime saved the draft. The next change to it saves again.
    pub fn draft_saved(&mut self) {
        self.boss.composer.dirty = false;
    }

    /// A word from the runtime, where a notice from a key goes.
    pub fn notice(&mut self, text: impl Into<String>) {
        self.live.notice = Some((text.into(), Instant::now()));
    }

    /// Move the desk to the foreman's thread after the boss asks for a plan.
    pub fn watch_foreman(&mut self, id: &str, name: &str, model: (String, String)) {
        match self.live.threads.iter().position(|thread| thread.agent.0 == id) {
            Some(index) => self.boss.cursor = index,
            None => {
                self.live.threads.push(Thread::new(AgentId::from(id), name, &model.0, &model.1, Instant::now()));
                self.boss.cursor = self.live.threads.len() - 1;
            }
        }
        self.boss.follow = true;
        self.boss.view = View::Desk;
    }

    /// A new theme invalidates every wrapped block. They wrap again on the next draw.
    pub fn rewind_wraps(&mut self) {
        for thread in &mut self.live.threads {
            thread.cache.clear();
        }
    }

    /// The one way a key changes anything. Returns what the runtime should do.
    pub fn press(&mut self, input: Input, now: Instant) -> Vec<Effect> {
        let (boss, live, vp) = (&mut self.boss, &mut self.live, &self.vp);
        match input {
            Input::Tick(_) => {
                if boss.pending_since.is_some_and(|t| now > t + Duration::from_millis(CHORD_MS)) {
                    boss.pending.clear();
                    boss.pending_since = None;
                    boss.hints.clear();
                }
                vec![]
            }
            Input::Paste(text) => paste(boss, live, text),
            Input::Key(key) => on_key(boss, live, vp, key, now),
        }
    }
}

fn paste(boss: &mut Boss, _live: &mut Live, text: String) -> Vec<Effect> {
    if boss.tray_open || boss.sheet_open || boss.frozen.is_some() {
        return vec![];
    }
    match (&mut boss.picker, &mut boss.prompt, boss.mode) {
        (Some(picker), _, _) => picker.buffer.insert(&text.replace('\n', " ")),
        (None, Some(prompt), _) => prompt.insert(&text.replace('\n', " ")),
        (None, None, Mode::Insert) => boss.composer.insert(&text),
        (None, None, Mode::Command) => boss.command.insert(&text.replace('\n', " ")),
        // A paste into NORMAL is the boss starting to write. It is his own act, not an event.
        (None, None, Mode::Normal) => {
            boss.mode = Mode::Insert;
            boss.focus = Focus::Composer;
            boss.composer.insert(&text);
        }
    }
    vec![Effect::SaveDraft]
}

fn on_key(boss: &mut Boss, live: &mut Live, vp: &Viewport, key: Key, _now: Instant) -> Vec<Effect> {
    if boss.sheet_open {
        match key {
            Key::Char(' ') | Key::Char('j') | Key::Down | Key::PgDn | Key::Enter | Key::Tab => boss.sheet_page += 1,
            Key::Char('k') | Key::Up | Key::PgUp => boss.sheet_page = boss.sheet_page.saturating_sub(1),
            _ => boss.sheet_open = false,
        }
        return vec![];
    }
    if let Some((_id, buffer)) = boss.question_answer.as_mut() {
        match key {
            Key::Esc => boss.question_answer = None,
            Key::Enter => {
                let (id, buffer) = boss.question_answer.take().expect("checked just above");
                let answer = buffer.text.trim().to_string();
                if !answer.is_empty() {
                    boss.questions_open = false;
                    return vec![Effect::ResolveQuestion { id, answer, source: "boss".into() }];
                }
            }
            _ => edit(buffer, key),
        }
        return vec![];
    }
    if boss.tray_open {
        return tray(boss, live, key);
    }
    if boss.picker.is_some() {
        return pick(boss, live, key);
    }
    if boss.prompt.is_some() {
        match key {
            Key::Esc => boss.prompt = None,
            Key::Enter => {
                let text = boss.prompt.as_ref().map(|p| p.text.trim().to_string()).unwrap_or_default();
                boss.prompt = None;
                if text.is_empty() {
                    boss.search = None;
                } else {
                    boss.search = Some(text);
                    boss.search_hit = 0;
                    jump_to_hit(boss, vp);
                }
            }
            _ => {
                if let Some(prompt) = boss.prompt.as_mut() {
                    edit(prompt, key);
                }
                return vec![];
            }
        }
        return vec![];
    }
    // A key being typed is a box of its own. No other key means anything until it is done.
    if let Some(entry) = boss.settings_edit.as_mut() {
        match key {
            Key::Esc => boss.settings_edit = None,
            Key::Enter => {
                let entry = boss.settings_edit.take().expect("checked just above");
                let text = entry.buffer.text.trim().to_string();
                return if entry.key { vec![Effect::SetKey { name: entry.name, value: text }] } else { vec![Effect::SetSetting { key: entry.name, value: text }] };
            }
            _ => edit(&mut entry.buffer, key),
        }
        return vec![];
    }
    // The popups take keys in NORMAL only. While the boss writes, every key is his.
    if boss.mode == Mode::Normal {
        if boss.settings_open {
            return settings(boss, live, key);
        }
        if boss.note.is_some() {
            return match key {
                Key::Esc => {
                    boss.note = None;
                    vec![]
                }
                Key::Enter => {
                    let text = boss.note.take().map(|note| note.text.trim().to_string()).unwrap_or_default();
                    if text.is_empty() { vec![] } else { vec![Effect::RejectOrder { note: text }] }
                }
                _ => {
                    edit(boss.note.as_mut().expect("checked just above"), key);
                    vec![]
                }
            };
        }
        if boss.order_open {
            return order_view(boss, live, key);
        }
        if boss.clarity_open {
            return clarity_view(boss, live, key);
        }
        if boss.questions_open {
            return worker_questions(boss, live, key);
        }
    }
    match boss.mode {
        Mode::Command => command_mode(boss, live, key),
        Mode::Insert => insert_mode(boss, live, key),
        Mode::Normal => normal(boss, live, vp, key, _now),
    }
}

/// The settings popup. Keys and what the Shop does.
fn settings(boss: &mut Boss, live: &mut Live, key: Key) -> Vec<Effect> {
    let rows = live.info.keys.len() + live.info.settings.len();
    match key {
        Key::Esc => boss.settings_open = false,
        Key::Char('j') | Key::Down => boss.settings_cursor = (boss.settings_cursor + 1).min(rows.saturating_sub(1)),
        Key::Char('k') | Key::Up => boss.settings_cursor = boss.settings_cursor.saturating_sub(1),
        Key::Enter => {
            let keys = live.info.keys.len();
            if let Some(row) = live.info.keys.get(boss.settings_cursor) {
                boss.settings_edit = Some(EditBox { name: row.env.clone(), key: true, buffer: Composer::default() });
            } else if let Some(row) = live.info.settings.get(boss.settings_cursor.saturating_sub(keys)) {
                boss.settings_edit = Some(EditBox { name: row.key.clone(), key: false, buffer: Composer::load(&row.value) });
            }
        }
        _ => {}
    }
    vec![]
}

/// The work order. A plan waiting on the boss, or one that is running.
fn order_view(boss: &mut Boss, live: &mut Live, key: Key) -> Vec<Effect> {
    boss.pending.push(key);
    let matched = boss.keymap.match_chord(Section::Workorder, &boss.pending);
    boss.pending.clear();
    let Match::Hit(chord) = matched else { return vec![] };
    let waiting = live.proposal.is_some();
    let units = if waiting {
        live.proposal.as_ref().map_or(0, |p| p.plan.order.units.len())
    } else if boss.order_report {
        // The report scrolls by row, and a wrapped row may be two.
        live.plan.as_ref().and_then(|plan| plan.report.as_ref()).map_or(0, |report| report.lines().count() * 2)
    } else {
        live.plan.as_ref().map_or(0, |plan| plan.order.units.len())
    };
    match chord.action {
        Action::Down | Action::Up => {
            boss.order_cursor = match chord.action {
                Action::Down => (boss.order_cursor + 1).min(units.saturating_sub(1)),
                _ => boss.order_cursor.saturating_sub(1),
            };
        }
        Action::ToggleUnit => {
            let order = live.proposal.as_ref().map(|proposal| (proposal.plan.clone(), boss.order_cursor));
            if let Some((plan, at)) = order.filter(|(plan, at)| *at < plan.order.units.len()) {
                toggle(boss, live, &plan, &plan.order.units[at].id);
            } else {
                return notice(live, "an approved order is not trimmed. Stop it and plan again");
            }
        }
        Action::Approve => {
            if !waiting {
                return notice(live, "nothing is waiting on you");
            }
            boss.order_open = false;
            boss.order_cursor = 0;
            boss.order_report = false;
            return vec![Effect::ApproveOrder];
        }
        Action::Reject => {
            if waiting {
                boss.note = Some(Composer::default());
            } else {
                return notice(live, "only a waiting order goes back");
            }
        }
        Action::MergeUnit => {
            let Some(plan) = live.plan.as_ref() else { return notice(live, "no order has run in this shift") };
            return match plan.order.units.get(boss.order_cursor) {
                Some(_) if plan.mergeable().contains(&boss.order_cursor) => vec![Effect::MergeUnit(boss.order_cursor)],
                Some(unit) => notice(live, format!("{}, {}. {}", unit.id, "not ready to come back", merge_word(plan.order.merge))),
                None => notice(live, "no unit under the cursor"),
            };
        }
        Action::ResumeSwarm => {
            if live.plan.is_some() {
                return vec![Effect::ResumeSwarm];
            }
            return notice(live, "no order has run in this shift");
        }
        Action::ToggleReport => boss.order_report = !boss.order_report,
        Action::Close => boss.order_open = false,
        _ => {}
    }
    vec![]
}

/// Drop a unit from a waiting order, with everything that waits on it. Or put
/// it back, when nothing it needs is out.
fn toggle(boss: &mut Boss, live: &mut Live, plan: &Plan, id: &str) {
    if boss.order_out.iter().any(|out| out == id) {
        let blocked = plan.order.units.iter().find(|unit| unit.id == id).and_then(|unit| unit.depends_on.iter().find(|dep| boss.order_out.iter().any(|out| out == dep.as_str())));
        match blocked {
            Some(dep) => {
                live.notice = Some((format!("turn {dep} back on first. {} depends on it", id), Instant::now()));
            }
            None => {
                boss.order_out.retain(|out| out != id);
                // Anything that was out only because of this one comes back with it.
                loop {
                    let back: Vec<String> = plan
                        .order
                        .units
                        .iter()
                        .filter(|unit| boss.order_out.iter().any(|out| out == unit.id.as_str()) && unit.depends_on.iter().all(|dep| !boss.order_out.iter().any(|out| out == dep.as_str())))
                        .map(|unit| unit.id.clone())
                        .collect();
                    if back.is_empty() {
                        break;
                    }
                    boss.order_out.retain(|out| !back.contains(out));
                }
            }
        }
        return;
    }
    let mut gone = vec![id.to_string()];
    loop {
        let more: Vec<String> = plan.order.units.iter().filter(|unit| !gone.contains(&unit.id) && unit.depends_on.iter().any(|dep| gone.contains(dep))).map(|unit| unit.id.clone()).collect();
        if more.is_empty() {
            break;
        }
        gone.extend(more);
    }
    boss.order_out.extend(gone);
}

fn worker_questions(boss: &mut Boss, live: &mut Live, key: Key) -> Vec<Effect> {
    boss.pending.push(key);
    let matched = boss.keymap.match_chord(Section::Clarity, &boss.pending);
    boss.pending.clear();
    let Match::Hit(chord) = matched else { return vec![] };
    let open: Vec<RaisedQuestion> = live.unresolved_questions().cloned().collect();
    match chord.action {
        Action::Down | Action::Up => {
            boss.questions_cursor = match chord.action {
                Action::Down => (boss.questions_cursor + 1).min(open.len().saturating_sub(1)),
                _ => boss.questions_cursor.saturating_sub(1),
            };
        }
        Action::AcceptDefaults => {
            if let Some(question) = open.get(boss.questions_cursor) {
                boss.questions_open = false;
                return vec![Effect::ResolveQuestion { id: question.id.clone(), answer: question.default.clone(), source: "boss_default".into() }];
            }
        }
        Action::Reply => {
            if let Some(question) = open.get(boss.questions_cursor) {
                boss.question_answer = Some((question.id.clone(), Composer::default()));
            }
        }
        Action::Close => {
            boss.questions_open = false;
            boss.question_answer = None;
        }
        _ => {}
    }
    vec![]
}

/// The clarity gate. Every question, with Chuma's default beside it.
fn clarity_view(boss: &mut Boss, live: &mut Live, key: Key) -> Vec<Effect> {
    boss.pending.push(key);
    let matched = boss.keymap.match_chord(Section::Clarity, &boss.pending);
    boss.pending.clear();
    let Match::Hit(chord) = matched else { return vec![] };
    let Some(intake) = live.intake.clone() else {
        boss.clarity_open = false;
        return vec![];
    };
    let open = intake.open().len();
    match chord.action {
        Action::Down | Action::Up => {
            boss.clarity_cursor = match chord.action {
                Action::Down => (boss.clarity_cursor + 1).min(open.saturating_sub(1)),
                _ => boss.clarity_cursor.saturating_sub(1),
            };
        }
        // Every default, taken at once. The plan is written with no model call for the answers.
        Action::AcceptDefaults => {
            boss.clarity_open = false;
            return vec![Effect::AnswerIntake { text: String::new() }];
        }
        // The questions drop into the draft. The boss answers after each colon and plans again.
        Action::Reply => {
            boss.clarity_open = false;
            boss.mode = Mode::Insert;
            boss.focus = Focus::Composer;
            boss.composer.set(&intake.reply_template());
            return vec![Effect::SaveDraft];
        }
        Action::Close => boss.clarity_open = false,
        _ => {}
    }
    vec![]
}

/// The composer keys that are not text. Shared by the command line and prompts.
fn edit(buffer: &mut Composer, key: Key) {
    match key {
        Key::Char(c) => buffer.insert_char(c),
        Key::Backspace => buffer.backspace(),
        Key::Delete => buffer.delete(),
        Key::Ctrl('w') => buffer.delete_word(),
        Key::Ctrl('z') => buffer.undo(),
        Key::Ctrl('y') => buffer.redo(),
        Key::Left => buffer.left(),
        Key::Right => buffer.right(),
        Key::Up => buffer.vertical(false),
        Key::Down => buffer.vertical(true),
        Key::Home => buffer.line_start(),
        Key::End => buffer.line_end(),
        _ => {}
    }
}

fn insert_mode(boss: &mut Boss, live: &mut Live, key: Key) -> Vec<Effect> {
    let was_dirty = boss.composer.dirty;
    match boss.keymap.match_chord(Section::Insert, &[key]) {
        Match::Hit(chord) => {
            return act(boss, live, None, chord.action, Instant::now());
        }
        // Every printable key is text.
        Match::Miss => {
            if let Key::Char(c) = key {
                boss.composer.insert_char(c);
            }
        }
        Match::Pending(_) => {}
    };
    draft_effect(was_dirty, boss)
}

fn command_mode(boss: &mut Boss, live: &mut Live, key: Key) -> Vec<Effect> {
    match key {
        Key::Esc => {
            boss.mode = Mode::Normal;
            boss.command = Composer::default();
        }
        Key::Enter => {
            let line = boss.command.text.trim().to_string();
            boss.command = Composer::default();
            boss.mode = Mode::Normal;
            if !line.is_empty() {
                boss.command_history.push(line.clone());
                boss.history_at = boss.command_history.len();
                return run_command(boss, live, &line);
            }
        }
        Key::Up => {
            if boss.history_at > 0 {
                boss.history_at -= 1;
                boss.command.set(&boss.command_history[boss.history_at]);
            }
        }
        Key::Down => {
            if boss.history_at < boss.command_history.len() {
                boss.history_at += 1;
                let text = boss.command_history.get(boss.history_at).cloned().unwrap_or_default();
                boss.command.set(&text);
            }
        }
        Key::Tab => {
            let typed = boss.command.text.trim_start_matches(':').to_string();
            let names: Vec<&str> = COMMANDS.iter().map(|c| c.0).filter(|n| n.starts_with(&typed)).collect();
            if let [one] = names[..] {
                boss.command.set(&format!(":{one} "));
            }
        }
        _ => edit(&mut boss.command, key),
    }
    let _ = live;
    vec![]
}

pub(crate) const COMMANDS: &[(&str, &str)] = &[
    ("q", "quit, even if someone is working"),
    ("agent", "who to talk to. :agent chuma"),
    ("model", "model for this thread. :model glm-5.4"),
    ("effort", "effort for this thread. :effort high"),
    ("persona", "persona weight, 0.0 to 1.0"),
    ("catwalk", "every agent live"),
    ("desk", "back to the desk"),
    ("floor", "show or hide the shop floor"),
    ("tray", "sign-offs waiting"),
    ("keys", "the hotkey cheatsheet"),
    ("undo", "put back the last file change. :undo 2"),
    ("stop", "stop this agent, or everyone with :stop all"),
    ("new", "a fresh shift"),
    ("shifts", "open an earlier shift"),
    ("private", "open or close the private bookshelf books"),
    ("theme", "watch theme. :theme dracula"),
    ("plan", "turn a brief into a work order. :plan, with the brief or with the draft"),
    ("goal", "one objective, planned and run until its check passes. :goal do x"),
    ("order", "the work order of this shift"),
    ("settings", "settings and API keys"),
    ("help", "every command"),
];

fn run_command(boss: &mut Boss, live: &mut Live, line: &str) -> Vec<Effect> {
    let line = line.trim_start_matches(':');
    let (name, arg) = line.split_once(' ').map(|(n, a)| (n, a.trim())).unwrap_or((line, ""));
    let Some(entry) = COMMANDS.iter().find(|c| c.0 == name) else {
        notice(live, format!("no command {name:?}. :help lists them"));
        return vec![];
    };
    let missing = |live: &mut Live| notice(live, format!(":{} needs a value. {}", entry.0, entry.1));
    match name {
        "q" => return vec![Effect::Quit],
        "agent" => {
            if arg.is_empty() {
                return open_picker(boss, live, Pick::Agent);
            }
            return pick_agent(boss, live, arg);
        }
        "model" => {
            if arg.is_empty() {
                return open_picker(boss, live, Pick::Model);
            }
            if live.info.models.iter().any(|(id, _)| id == arg) {
                thread_at(boss, live).model = arg.to_string();
            } else {
                return missing(live);
            }
        }
        "effort" => {
            if live.info.models.iter().any(|(id, efforts)| id == arg || efforts.iter().any(|e| e == arg)) {
                thread_at(boss, live).effort = arg.to_string();
            } else {
                return missing(live);
            }
        }
        "persona" => match arg.parse::<f64>() {
            Ok(weight) if (0.0..=1.0).contains(&weight) => thread_at(boss, live).persona = weight,
            _ => return missing(live),
        },
        "catwalk" => boss.view = View::Catwalk,
        "desk" => boss.view = View::Desk,
        "floor" => boss.floor_open = !boss.floor_open,
        "tray" => boss.tray_open = true,
        "keys" => return vec![Effect::OpenCheatsheet],
        "undo" => return vec![Effect::Undo(arg.parse().unwrap_or(1))],
        "stop" => {
            if arg == "all" {
                return vec![Effect::StopAll];
            }
            let agent = thread_at(boss, live).agent.clone();
            return vec![Effect::Stop(agent)];
        }
        "new" => return vec![Effect::NewShift],
        "shifts" => return open_picker(boss, live, Pick::Shift),
        "private" => {
            live.private = !live.private;
            return vec![Effect::SetPrivate(live.private)];
        }
        "theme" => {
            if arg.is_empty() {
                return missing(live);
            }
            boss.themes.1 = arg.to_string();
            return vec![Effect::ReloadTheme];
        }
        "plan" => {
            let brief = if arg.is_empty() { boss.composer.take() } else { arg.to_string() };
            if brief.trim().is_empty() {
                return missing(live);
            }
            return vec![Effect::StartPlan { brief, goal: false }, Effect::SaveDraft];
        }
        "goal" => {
            if arg.is_empty() {
                return missing(live);
            }
            return vec![Effect::StartPlan { brief: arg.to_string(), goal: true }];
        }
        "order" => return open_order(boss, live),
        "settings" => {
            boss.settings_open = true;
            boss.settings_cursor = 0;
            boss.view = View::Desk;
        }
        // Every command is too many for a notice. They page like the hotkeys do.
        "help" => {
            boss.sheet_open = true;
            boss.sheet = Sheet::Commands;
            boss.sheet_page = 0;
        }
        _ => {}
    }
    vec![]
}

/// Every command and what it does, for the paged popup.
pub(crate) fn commands_text() -> String {
    let mut out = String::from("Commands\n");
    for (name, desc) in COMMANDS {
        out.push_str(&format!("\n  :{name}\n    {desc}"));
    }
    out.push_str("\n\nEsc clears what is on screen. A command with no value says what it needs.\n");
    out
}

/// The thread the Desk is on. The first stands in if the cursor is past the end.
fn thread_at<'a>(boss: &mut Boss, live: &'a mut Live) -> &'a mut Thread {
    if live.threads.is_empty() {
        live.threads.push(Thread::new(AgentId::from("c-001"), "C-001", "", "high", Instant::now()));
    }
    if boss.cursor >= live.threads.len() {
        boss.cursor = 0;
    }
    &mut live.threads[boss.cursor]
}

fn notice(live: &mut Live, text: impl Into<String>) -> Vec<Effect> {
    live.notice = Some((text.into(), Instant::now()));
    vec![]
}

fn open_picker(boss: &mut Boss, live: &Live, kind: Pick) -> Vec<Effect> {
    let items = match kind {
        Pick::Agent => live.info.staff.iter().map(|(id, name, title)| (id.clone(), format!("{name}  {title}"))).collect(),
        Pick::Model => live.info.models.iter().map(|(id, efforts)| (id.clone(), efforts.join("/"))).collect(),
        Pick::Shift => live.info.shifts.iter().map(|(id, title)| (id.clone(), title.clone())).collect(),
    };
    boss.picker = Some(Picker { kind, buffer: Composer::default(), selected: 0, items });
    vec![]
}

fn pick(boss: &mut Boss, live: &mut Live, key: Key) -> Vec<Effect> {
    let (kind, matches) = {
        let picker = boss.picker.as_ref().expect("checked by the caller");
        (picker.kind, fuzzy(&picker.buffer.text, &picker.items))
    };
    match key {
        Key::Esc => boss.picker = None,
        Key::Enter => {
            let chosen = matches.get(picker_cursor(boss)).and_then(|i| boss.picker.as_ref().and_then(|p| p.items.get(*i)).cloned());
            boss.picker = None;
            if let Some((id, _)) = chosen {
                return match kind {
                    Pick::Agent => pick_agent(boss, live, &id),
                    Pick::Model => {
                        thread_at(boss, live).model = id;
                        vec![]
                    }
                    Pick::Shift => vec![Effect::OpenShift(id)],
                };
            }
        }
        Key::Up => shift_cursor(boss, true, &matches),
        Key::Down => shift_cursor(boss, false, &matches),
        _ => {
            if let Some(picker) = boss.picker.as_mut() {
                edit(&mut picker.buffer, key);
            }
        }
    }
    vec![]
}

fn picker_cursor(boss: &Boss) -> usize {
    boss.picker.as_ref().map(|p| p.selected).unwrap_or(0)
}

fn shift_cursor(boss: &mut Boss, up: bool, matches: &[usize]) {
    if let Some(picker) = boss.picker.as_mut() {
        picker.selected = match (up, picker.selected, matches.len()) {
            (true, 0, _) => 0,
            (true, selected, _) => selected - 1,
            (false, selected, len) => (selected + 1).min(len.saturating_sub(1)),
        };
    }
}

/// Start talking to a staff member. The thread is created the first time.
fn pick_agent(boss: &mut Boss, live: &mut Live, id: &str) -> Vec<Effect> {
    let Some((_, name, _)) = live.info.staff.iter().find(|(staff_id, _, _)| staff_id == id).cloned() else {
        return notice(live, format!("no profile named {id:?}"));
    };
    if let Some(index) = live.threads.iter().position(|t| t.agent.0 == id) {
        boss.cursor = index;
    } else {
        let (model, effort) = live
            .info
            .models
            .first()
            .map(|(id, efforts)| (id.clone(), sweatshop_core::catalog::starting_effort(efforts)))
            .unwrap_or_default();
        live.threads.push(Thread::new(AgentId(id.to_string()), &name, &model, &effort, Instant::now()));
        boss.cursor = live.threads.len() - 1;
    }
    boss.follow = true;
    boss.view = View::Desk;
    vec![]
}

fn tray(boss: &mut Boss, live: &mut Live, key: Key) -> Vec<Effect> {
    boss.pending.push(key);
    let matched = boss.keymap.match_chord(Section::Tray, &boss.pending);
    boss.pending.clear();
    let Match::Hit(chord) = matched else { return vec![] };
    let count = live.tray.len();
    match chord.action {
        Action::Down | Action::Up => {
            boss.tray_cursor = match chord.action {
                Action::Down => (boss.tray_cursor + 1).min(count.saturating_sub(1)),
                _ => boss.tray_cursor.saturating_sub(1),
            };
        }
        Action::Approve | Action::Deny => {
            if let Some(item) = live.tray.get(boss.tray_cursor).cloned() {
                live.tray.remove(boss.tray_cursor);
                boss.tray_cursor = boss.tray_cursor.min(count.saturating_sub(2));
                if live.tray.is_empty() {
                    boss.tray_open = false;
                }
                return vec![Effect::Answer { id: item.id, approved: chord.action == Action::Approve }];
            }
        }
        Action::ApproveAll => {
            let answers = live.tray.drain(..).map(|item| Effect::Answer { id: item.id, approved: true }).collect();
            boss.tray_open = false;
            return answers;
        }
        Action::Close => boss.tray_open = false,
        _ => {}
    }
    vec![]
}

fn normal(boss: &mut Boss, live: &mut Live, vp: &Viewport, key: Key, now: Instant) -> Vec<Effect> {
    let section = match boss.view {
        View::Desk => Section::Normal,
        View::Catwalk => Section::Catwalk,
        View::Micromanage => Section::Micromanage,
    };
    boss.pending.push(key);
    match boss.keymap.match_chord(section, &boss.pending) {
        Match::Hit(chord) => {
            clear_chord(boss);
            act(boss, live, Some(vp), chord.action, now)
        }
        Match::Pending(hints) => {
            boss.pending_since = Some(now);
            boss.hints = hints;
            vec![]
        }
        Match::Miss => {
            if boss.pending.len() > 1 {
                // The earlier keys were a dead end. This key is judged on its own.
                clear_chord(boss);
                return normal(boss, live, vp, key, now);
            }
            clear_chord(boss);
            vec![]
        }
    }
}

fn clear_chord(boss: &mut Boss) {
    boss.pending.clear();
    boss.pending_since = None;
    boss.hints.clear();
}

/// Subsequence match, contiguous letters score higher. Deterministic.
/// The order is the order the picker draws.
pub(crate) fn fuzzy(query: &str, items: &[(String, String)]) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return (0..items.len()).collect();
    }
    let mut scored: Vec<(i32, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, (id, label))| Some((matched_positions(&query, &format!("{id} {label}").to_lowercase())?.0, i)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, i)| i).collect()
}

/// Where the letters of a query land in a haystack, lowercased by the caller.
/// None when they do not. The score counts contiguous letters higher. The
/// positions are byte offsets, so a picker can light up what matched.
pub(crate) fn matched_positions(query: &str, hay: &str) -> Option<(i32, Vec<usize>)> {
    let mut last: Option<usize> = None;
    let mut score = 0;
    let mut cursor = 0;
    let mut found = Vec::new();
    for c in query.chars() {
        let at = hay[cursor..].find(c).map(|p| cursor + p)?;
        score += if last == Some(at.saturating_sub(1)) { 3 } else { 1 };
        last = Some(at);
        cursor = at + c.len_utf8();
        found.push(at);
    }
    Some((score, found))
}

fn jump_to_hit(boss: &mut Boss, vp: &Viewport) {
    if let Some(line) = vp.search_lines.get(boss.search_hit).copied() {
        boss.follow = false;
        boss.offset = line.saturating_sub(vp.height / 2);
    } else {
        boss.follow = true;
    }
}

fn act(boss: &mut Boss, live: &mut Live, vp: Option<&Viewport>, action: Action, now: Instant) -> Vec<Effect> {
    // The composer's keys touch nothing else.
    if matches!(
        action,
        Action::ToNormal
            | Action::Insert
            | Action::Append
            | Action::OpenLine
            | Action::Newline
            | Action::Indent
            | Action::Backspace
            | Action::Delete
            | Action::DeleteWord
            | Action::DraftUndo
            | Action::DraftRedo
            | Action::LineStart
            | Action::LineEnd
    ) {
        return desk_compose(boss, action);
    }
    // Enter sends from INSERT only when the keymap says so.
    if action == Action::Send && boss.mode == Mode::Insert {
        return desk(boss, live, vp.cloned().unwrap_or_default(), action);
    }
    // In INSERT, Left Right Up Down belong to the cursor.
    if boss.mode == Mode::Insert {
        return desk_compose(boss, action);
    }
    if boss.view == View::Desk {
        return desk(boss, live, vp.cloned().unwrap_or_default(), action);
    }
    watch(boss, live, vp.cloned().unwrap_or_default(), action, now)
}

/// Keys on the Desk.
fn desk(boss: &mut Boss, live: &mut Live, vp: Viewport, action: Action) -> Vec<Effect> {
    match action {
        Action::Left | Action::Right => {
            let count = live.threads.len().max(1);
            boss.cursor = match action {
                Action::Right => (boss.cursor + 1) % count,
                _ => (boss.cursor + count - 1) % count,
            };
            boss.follow = true;
            vec![]
        }
        Action::Up if boss.focus == Focus::Floor => {
            boss.floor_cursor = boss.floor_cursor.saturating_sub(1);
            vec![]
        }
        Action::Down if boss.focus == Focus::Floor => {
            boss.floor_cursor = (boss.floor_cursor + 1).min(live.floor().len().saturating_sub(1));
            vec![]
        }
        // On the floor the row under the cursor is the agent.
        Action::Send if boss.focus == Focus::Floor => {
            if let Some(index) = live.floor_rows().get(boss.floor_cursor).copied() {
                boss.cursor = index;
            }
            boss.focus = Focus::Composer;
            boss.follow = true;
            vec![]
        }
        Action::Send => {
            let (busy, name) = (thread_at(boss, live).is_busy(), thread_at(boss, live).name.clone());
            if busy {
                return notice(live, format!("{name} is still working. One message at a time."));
            }
            let text = boss.composer.take();
            if text.trim().is_empty() {
                return notice(live, "nothing to send. Type it first.");
            }
            boss.follow = true;
            let agent = thread_at(boss, live).agent.clone();
            vec![Effect::Send { agent, text }, Effect::SaveDraft]
        }
        Action::StopAgent if boss.focus == Focus::Floor => match live.floor_rows().get(boss.floor_cursor).and_then(|i| live.threads.get(*i)).filter(|t| t.is_busy()) {
            Some(thread) => vec![Effect::Stop(thread.agent.clone())],
            None => notice(live, "nobody there is running"),
        },
        Action::StopAgent => match live.threads.get(boss.cursor).filter(|t| t.is_busy()) {
            Some(thread) => vec![Effect::Stop(thread.agent.clone())],
            None => notice(live, "nobody there is running"),
        },
        Action::Quit => {
            if live.anyone_busy() {
                notice(live, "someone is still working. x stops them, or :q quits anyway")
            } else {
                vec![Effect::Quit]
            }
        }
        Action::YankMessage => {
            let text = live.threads.get(boss.cursor).and_then(|t| t.blocks.iter().rev().find_map(|b| match b {
                Block::Assistant { text, .. } => Some(text.clone()),
                _ => None,
            }));
            match text {
                Some(text) => vec![Effect::Yank(text)],
                None => notice(live, "nothing to yank yet"),
            }
        }
        _ => shared(boss, live, &vp, action),
    }
}

/// Keys on the Catwalk and in Micromanage.
fn watch(boss: &mut Boss, live: &mut Live, vp: Viewport, action: Action, now: Instant) -> Vec<Effect> {
    match action {
        Action::Left | Action::Right | Action::Up | Action::Down if boss.view == View::Catwalk => {
            let cols = vp.tile_cols.max(1);
            let rows = vp.tiles.len().div_ceil(cols).max(1);
            let (col, row) = (boss.tile % cols, boss.tile / cols);
            let (col, row) = match action {
                Action::Left => (col.saturating_sub(1), row),
                Action::Right => ((col + 1).min(cols - 1), row),
                Action::Up => (col, row.saturating_sub(1)),
                _ => (col, (row + 1).min(rows - 1)),
            };
            boss.tile = (row * cols + col).min(vp.tiles.len().saturating_sub(1));
            vec![]
        }
        Action::Up | Action::Down | Action::HalfUp | Action::HalfDown | Action::Top | Action::Bottom => {
            let step = |boss: &mut Boss, up: bool, amount: u16| {
                boss.watch_offset = if up { boss.watch_offset.saturating_sub(amount) } else { boss.watch_offset.saturating_add(amount) }
            };
            match action {
                Action::Up => step(boss, true, 1),
                Action::Down => step(boss, false, 1),
                Action::HalfUp => step(boss, true, vp.watch_height / 2),
                Action::HalfDown => step(boss, false, vp.watch_height / 2),
                Action::Top => boss.watch_offset = 0,
                _ => boss.watch_offset = u16::MAX,
            }
            boss.frozen = None;
            vec![]
        }
        Action::OpenAgent => {
            if let Some(index) = vp.tiles.get(boss.tile).copied() {
                open_watch(boss, index);
            }
            vec![]
        }
        Action::PrevAgent | Action::NextAgent => {
            let watchable: Vec<usize> = (0..live.threads.len()).filter(|i| live.threads[*i].has_work).collect();
            if let Some(at) = watchable.iter().position(|i| *i == boss.watch) {
                let count = watchable.len();
                let next = match action {
                    Action::NextAgent => (at + 1) % count,
                    _ => (at + count - 1) % count,
                };
                open_watch(boss, watchable[next]);
            }
            vec![]
        }
        Action::ToggleFullDiff => {
            boss.full_diff = !boss.full_diff;
            vec![]
        }
        Action::TypeToAgent => {
            boss.cursor = boss.watch.min(live.threads.len().saturating_sub(1));
            boss.view = View::Desk;
            boss.trail.clear();
            boss.follow = true;
            boss.focus = Focus::Composer;
            boss.mode = Mode::Insert;
            vec![Effect::SaveDraft]
        }
        Action::Freeze => {
            boss.frozen = Some(now);
            vec![]
        }
        Action::Back => {
            boss.view = boss.trail.pop().unwrap_or(View::Desk);
            if boss.view == View::Desk {
                boss.focus = Focus::Composer;
                boss.follow = true;
            }
            vec![]
        }
        Action::StopAgent => match live.threads.get(boss.watch).filter(|t| t.is_busy()) {
            Some(thread) => vec![Effect::Stop(thread.agent.clone())],
            None => notice(live, "nobody there is running"),
        },
        _ => shared(boss, live, &vp, action),
    }
}

/// Keys that mean the same in every view.
fn shared(boss: &mut Boss, live: &mut Live, vp: &Viewport, action: Action) -> Vec<Effect> {
    match action {
        Action::Up | Action::Down | Action::HalfUp | Action::HalfDown | Action::Top | Action::Bottom => {
            match action {
                Action::Up => scroll(boss, vp, true, 1),
                Action::Down => scroll(boss, vp, false, 1),
                Action::HalfUp => scroll(boss, vp, true, vp.height / 2),
                Action::HalfDown => scroll(boss, vp, false, vp.height / 2),
                Action::Top => {
                    boss.follow = false;
                    boss.offset = 0;
                }
                _ => boss.follow = true,
            }
            vec![]
        }
        Action::JumpPrev | Action::JumpNext => {
            let top = if boss.follow { vp.total.saturating_sub(vp.height) } else { boss.offset };
            let mut found = None;
            for (_index, start) in &vp.block_lines {
                match action {
                    // The last block that starts above the top line.
                    Action::JumpPrev => {
                        if *start < top {
                            found = Some(*start);
                        }
                    }
                    // The first block that starts below it.
                    _ => {
                        if *start > top {
                            found = Some(*start);
                            break;
                        }
                    }
                }
            }
            if let Some(start) = found {
                boss.follow = false;
                boss.offset = start;
            }
            vec![]
        }
        Action::FocusLeft | Action::FocusRight | Action::FocusUp | Action::FocusDown => {
            boss.focus = match (action, boss.focus) {
                (Action::FocusRight, _) => Focus::Floor,
                (Action::FocusDown, _) => Focus::Composer,
                _ => Focus::Transcript,
            };
            if boss.focus == Focus::Floor {
                boss.floor_cursor = 0;
            }
            vec![]
        }
        Action::Left | Action::Right if boss.focus == Focus::Floor => {
            // On the floor, h and l do nothing. j and k walk the rows.
            vec![]
        }
        Action::Undo => vec![Effect::Undo(1)],
        Action::Catwalk => {
            boss.view = View::Catwalk;
            boss.trail.clear();
            vec![]
        }
        Action::ToggleFloor => {
            boss.floor_open = !boss.floor_open;
            if !boss.floor_open {
                boss.focus = Focus::Transcript;
            }
            vec![]
        }
        Action::StopSwarm => {
            if live.anyone_busy() || live.plan.as_ref().is_some_and(|plan| plan.status == OrderStatus::Running) {
                vec![Effect::StopAll, Effect::StopSwarm]
            } else {
                notice(live, "nobody is running")
            }
        }
        Action::Live => {
            boss.frozen = None;
            boss.watch_offset = 0;
            boss.follow = true;
            vec![]
        }
        Action::Plan => {
            // A brief with questions open is answered by the draft.
            if let Some(intake) = live.intake.as_ref().filter(|intake| !intake.open().is_empty() && live.proposal.is_none()) {
                let text = boss.composer.take();
                if text.trim().is_empty() {
                    return notice(live, format!("{} questions are open. Answer them in the draft, or take every default in the questions popup", intake.open().len()));
                }
                return vec![Effect::AnswerIntake { text }, Effect::SaveDraft];
            }
            let text = boss.composer.take();
            if text.trim().is_empty() {
                return notice(live, "nothing to plan. Type the brief first");
            }
            boss.follow = true;
            vec![Effect::StartPlan { brief: text, goal: false }, Effect::SaveDraft]
        }
        Action::Clarity => {
            if live.intake.as_ref().is_some_and(|intake| !intake.open().is_empty()) {
                boss.clarity_open = true;
                boss.clarity_cursor = 0;
                boss.view = View::Desk;
                vec![]
            } else {
                notice(live, "no questions are open")
            }
        }
        Action::WorkerQuestions => {
            if live.unresolved_questions().next().is_some() {
                boss.questions_open = true;
                boss.questions_cursor = 0;
                boss.view = View::Desk;
                vec![]
            } else {
                notice(live, "no worker questions are unresolved")
            }
        }
        Action::Settings => {
            boss.settings_open = true;
            boss.settings_cursor = 0;
            boss.view = View::Desk;
            vec![]
        }
        Action::WorkOrder => open_order(boss, live),
        Action::Search => {
            boss.prompt = Some(Composer::default());
            vec![]
        }
        Action::SearchNext | Action::SearchPrev => {
            if let Some(query) = boss.search.clone() {
                let count = vp.search_lines.len();
                if count == 0 {
                    notice(live, format!("nothing else matches {query:?}"));
                } else {
                    boss.search_hit = match action {
                        Action::SearchNext => (boss.search_hit + 1) % count,
                        _ => (boss.search_hit + count - 1) % count,
                    };
                    jump_to_hit(boss, vp);
                }
            }
            vec![]
        }
        Action::Command => {
            boss.mode = Mode::Command;
            boss.command = Composer::default();
            boss.history_at = boss.command_history.len();
            vec![]
        }
        Action::PickAgent => open_picker(boss, live, Pick::Agent),
        Action::PickModel => open_picker(boss, live, Pick::Model),
        Action::PickShift => open_picker(boss, live, Pick::Shift),
        Action::Tray => {
            boss.tray_open = true;
            boss.tray_cursor = 0;
            vec![]
        }
        Action::Cheatsheet => vec![Effect::OpenCheatsheet],
        Action::Clear => {
            boss.search = None;
            live.notice = None;
            vec![]
        }
        Action::Close => {
            boss.tray_open = false;
            boss.sheet_open = false;
            vec![]
        }
        _ => vec![],
    }
}

/// The work order of this shift, over the body. It opens on a key and never by itself.
fn open_order(boss: &mut Boss, live: &mut Live) -> Vec<Effect> {
    if live.proposal.is_none() && live.plan.is_none() {
        return notice(live, "no work order in this shift yet");
    }
    boss.order_open = true;
    boss.order_cursor = 0;
    boss.order_report = false;
    boss.view = View::Desk;
    vec![]
}

impl Model {
    /// A round of the goal ended and its check ran. The goal goes round again,
    /// or it stops here.
    pub fn goal_landed(&mut self, result: Option<(bool, String)>) -> Vec<Effect> {
        let Some(mut goal) = self.live.goal.take() else {
            return vec![];
        };
        let spent = self.live.plan.as_ref().map(Plan::spent).unwrap_or_default();
        let output = result.as_ref().map(|(_, output)| output.as_str()).unwrap_or("");
        let finished = goal.landed(spent, result.as_ref().map(|(ok, _)| *ok), output);
        // The next event carries the goal back in, the same way a replay does.
        if finished {
            self.notice(format!("The goal is {}. {}", goal.status.word(), goal.note.clone().unwrap_or_default()));
            vec![Effect::RecordGoal(goal)]
        } else {
            goal.round += 1;
            self.notice(format!("Round {} did not pass the check. The goal is planned again, and the plan waits for you", goal.round - 1));
            vec![Effect::NextRound { brief: goal.brief.clone(), goal }]
        }
    }
}

fn scroll(boss: &mut Boss, vp: &Viewport, up: bool, amount: u16) {
    let top = if boss.follow { vp.total.saturating_sub(vp.height) } else { boss.offset };
    if up {
        boss.follow = false;
        boss.offset = top.saturating_sub(amount);
    } else {
        boss.offset = top.saturating_add(amount).min(vp.total.saturating_sub(vp.height));
        boss.follow = boss.offset >= vp.total.saturating_sub(vp.height);
    }
}

fn open_watch(boss: &mut Boss, index: usize) {
    boss.trail.push(boss.view);
    boss.watch = index;
    boss.view = View::Micromanage;
    boss.watch_offset = 0;
    boss.frozen = None;
}

/// The composer's own keys. Only these run in INSERT.
/// The draft saves on every change. An action that changed nothing saves nothing.
fn draft_effect(was_dirty: bool, boss: &Boss) -> Vec<Effect> {
    if boss.composer.dirty && !was_dirty { vec![Effect::SaveDraft] } else { vec![] }
}

fn desk_compose(boss: &mut Boss, action: Action) -> Vec<Effect> {
    let was_dirty = boss.composer.dirty;
    match action {
        Action::ToNormal => {
            boss.mode = Mode::Normal;
            boss.focus = Focus::Composer;
            boss.pending.clear();
            boss.hints.clear();
        }
        Action::Insert => {
            boss.mode = Mode::Insert;
            boss.focus = Focus::Composer;
        }
        Action::Append => {
            boss.mode = Mode::Insert;
            boss.focus = Focus::Composer;
            boss.composer.cursor = boss.composer.text.len();
        }
        Action::OpenLine => {
            boss.mode = Mode::Insert;
            boss.focus = Focus::Composer;
            boss.composer.newline();
        }
        Action::Newline => boss.composer.newline(),
        Action::Indent => boss.composer.indent(),
        Action::Backspace => boss.composer.backspace(),
        Action::Delete => boss.composer.delete(),
        Action::DeleteWord => boss.composer.delete_word(),
        Action::DraftUndo => boss.composer.undo(),
        Action::DraftRedo => boss.composer.redo(),
        Action::LineStart => boss.composer.line_start(),
        Action::LineEnd => boss.composer.line_end(),
        Action::Left => boss.composer.left(),
        Action::Right => boss.composer.right(),
        Action::Up => boss.composer.vertical(false),
        Action::Down => boss.composer.vertical(true),
        _ => {}
    }
    draft_effect(was_dirty, boss)
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;

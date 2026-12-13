//! Events. The only thing the core emits and the only thing a client reads.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

/// Who did it. A staff profile id such as `chuma`, or a contractor badge such as `c-001`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct AgentId(pub String);

impl std::fmt::Display for AgentId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for AgentId {
    fn from(s: &str) -> Self {
        AgentId(s.to_string())
    }
}

/// A tool call as the model issued it.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct ToolCallRec {
    pub id: String,
    pub tool: String,
    #[serde(default)]
    pub arguments: serde_json::Value,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Default, PartialEq)]
pub enum StopReason {
    #[default]
    Stop,
    ToolCalls,
    Length,
    Cancelled,
    Error,
}

/// Token counts from one model call. `cached` is a subset of `input`.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Usage {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    /// True when the provider returned no usage and these numbers are estimated.
    pub estimated: bool,
}

impl Usage {
    pub fn total(&self) -> u64 {
        self.input + self.output
    }
}

impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, rhs: Usage) {
        self.input += rhs.input;
        self.cached += rhs.cached;
        self.output += rhs.output;
        self.estimated |= rhs.estimated;
    }
}

/// What a call cost. A subscription counts credits against a rolling quota. A
/// pay as you go provider counts dollars against a balance. A sum across
/// providers carries both.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Charge {
    pub credits: f64,
    pub usd: f64,
}

impl Charge {
    pub fn credits(amount: f64) -> Self {
        Charge { credits: amount, usd: 0.0 }
    }

    pub fn is_zero(&self) -> bool {
        self.credits == 0.0 && self.usd == 0.0
    }
}

impl std::ops::Add for Charge {
    type Output = Charge;

    fn add(self, rhs: Charge) -> Charge {
        Charge { credits: self.credits + rhs.credits, usd: self.usd + rhs.usd }
    }
}

impl std::ops::AddAssign for Charge {
    fn add_assign(&mut self, rhs: Charge) {
        *self = *self + rhs;
    }
}

impl std::fmt::Display for Charge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.usd > 0.0 {
            return write!(f, "${:.4}", self.usd);
        }
        write!(f, "{:.3} credits", self.credits)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct JevRecord {
    pub question: String,
    #[serde(default)]
    pub outcome: Option<f64>,
    #[serde(default)]
    pub confidence: Option<f64>,
}

/// Everything that happens. Variants without `skip` are persisted to the shift
/// log. The delta and heartbeat variants are live only, they are coalesced into
/// the [`Event::Assistant`] record that follows them.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Event {
    User {
        id: String,
        agent: AgentId,
        text: String,
        /// A short line for the desk, when the text is a prompt the harness wrote.
        #[serde(default)]
        shown: Option<String>,
    },
    /// One finished assistant turn. Authoritative. A client may receive it with
    /// or without the deltas that streamed before it.
    Assistant {
        id: String,
        agent: AgentId,
        model: String,
        reasoning: String,
        text: String,
        tool_calls: Vec<ToolCallRec>,
        usage: Usage,
        stop: StopReason,
    },
    ToolResult {
        agent: AgentId,
        call_id: String,
        tool: String,
        ok: bool,
        summary: String,
    },
    FileChange {
        agent: AgentId,
        call_id: String,
        /// Absolute, so an undo needs nothing else.
        path: String,
        /// Unified diff, capped.
        patch: String,
        added: u64,
        removed: u64,
        /// Id of the stored pre-change content, for undo.
        checkpoint: Option<String>,
        /// Id of the content as written. An undo only runs on a file still in that state.
        #[serde(default)]
        after: Option<String>,
    },
    AgentStarted {
        agent: AgentId,
        model: String,
        /// Chosen per run. No profile owns one.
        #[serde(default)]
        effort: String,
        #[serde(default)]
        persona: f64,
    },
    AgentStopped {
        agent: AgentId,
        reason: String,
    },
    SignOff {
        id: String,
        agent: AgentId,
        tool: String,
        title: String,
        detail: String,
    },
    SignOffResolved {
        id: String,
        approved: bool,
    },
    /// An agent raised a question while it worked. Nobody answers while it
    /// works, so it carries the default the agent went on with.
    Question {
        id: String,
        agent: AgentId,
        ask: String,
        default: String,
    },
    QuestionResolved {
        id: String,
        answer: String,
        source: String,
        at: String,
    },
    Flag {
        agent: AgentId,
        flag: String,
        on: bool,
    },
    Usage {
        agent: AgentId,
        provider: String,
        model: String,
        /// The effort of the call, so the ledger can weigh it against the outcome.
        #[serde(default)]
        effort: String,
        usage: Usage,
        charge: Charge,
    },
    Jev {
        agent: AgentId,
        questions: usize,
        ms: u64,
        cached: bool,
        #[serde(default)]
        records: Vec<JevRecord>,
        #[serde(default)]
        content_hash: String,
        #[serde(default)]
        unit_kind: String,
        #[serde(default)]
        charge: Option<Charge>,
    },
    Notice {
        text: String,
    },
    /// A Work Order snapshot. The latest one wins.
    WorkOrder {
        json: serde_json::Value,
    },
    /// An intake snapshot for the clarity gate. The latest one wins.
    Intake {
        json: serde_json::Value,
    },
    /// A goal snapshot. The latest one wins.
    Goal {
        json: serde_json::Value,
    },

    // ---- live only, never persisted ----
    #[serde(skip)]
    ReasoningDelta {
        agent: AgentId,
        text: String,
    },
    #[serde(skip)]
    TextDelta {
        agent: AgentId,
        text: String,
    },
    #[serde(skip)]
    ToolArgsDelta {
        agent: AgentId,
        call: usize,
        text: String,
    },
    #[serde(skip)]
    Heartbeat {
        agent: AgentId,
    },
    /// Every agent stopped. Sent once when the shop goes quiet.
    #[serde(skip)]
    Idle,
}

impl Event {
    pub fn agent(&self) -> Option<&AgentId> {
        use Event::*;
        Some(match self {
            User { agent, .. }
            | Assistant { agent, .. }
            | ToolResult { agent, .. }
            | FileChange { agent, .. }
            | AgentStarted { agent, .. }
            | AgentStopped { agent, .. }
            | SignOff { agent, .. }
            | Question { agent, .. }
            | Flag { agent, .. }
            | Usage { agent, .. }
            | Jev { agent, .. }
            | ReasoningDelta { agent, .. }
            | TextDelta { agent, .. }
            | ToolArgsDelta { agent, .. }
            | Heartbeat { agent } => agent,
            Notice { .. } | WorkOrder { .. } | Intake { .. } | Goal { .. }
            | SignOffResolved { .. } | QuestionResolved { .. } | Idle => return None,
        })
    }

    pub fn is_live_only(&self) -> bool {
        use Event::*;
        matches!(
            self,
            ReasoningDelta { .. }
                | TextDelta { .. }
                | ToolArgsDelta { .. }
                | Heartbeat { .. }
                | Idle
        )
    }
}

/// Broadcast bus. Publishers never block on a slow client. A client that falls
/// behind gets [`broadcast::error::RecvError::Lagged`] and must replay from the
/// shift log.
#[derive(Clone)]
pub struct Bus {
    tx: broadcast::Sender<Arc<Event>>,
}

impl Default for Bus {
    fn default() -> Self {
        Self::new()
    }
}

impl Bus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(16_384);
        Bus { tx }
    }

    pub fn publish(&self, event: Event) {
        let _ = self.tx.send(Arc::new(event));
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Arc<Event>> {
        self.tx.subscribe()
    }
}

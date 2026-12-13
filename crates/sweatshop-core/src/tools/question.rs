//! The question tool. An agent raises a question for the boss while it works.
//!
//! Nobody answers while it works, so a question never waits. The agent states
//! the default it will use and carries on. The Shop Floor shows it asking.
//! [shelf: sweaty-shop/manual/work-modes]

use serde_json::{json, Value};

use super::{tool, ToolCtx, ToolOutput};

/// A question and its default are one line each on the floor. The rest stays in the log.
const LINE: usize = 400;

pub struct Question;

impl Question {
    async fn run(&self, ctx: &ToolCtx, args: Value) -> ToolOutput {
        let line = |key: &str| args[key].as_str().map(str::trim).filter(|text| !text.is_empty()).map(|text| text.chars().take(LINE).collect::<String>());
        let Some(ask) = line("ask") else {
            return ToolOutput::error("question needs an ask. One question, in one sentence.");
        };
        let Some(default) = line("default") else {
            return ToolOutput::error("question needs a default. What you will do unless the boss says otherwise.");
        };
        ctx.bus.publish(crate::event::Event::Question { id: crate::shift::new_id("q"), agent: ctx.agent.clone(), ask: ask.clone(), default });
        ToolOutput::ok("Raised. Nobody answers while you work. Do what you said in default, and say so in your reply.", format!("raised a question. {ask}"))
    }
}

tool!(
    Question,
    "question",
    "Raise a question for the boss while you work. Nobody answers, so state the default you will use until they do.",
    json!({
        "type": "object",
        "properties": {
            "ask": {"type": "string", "description": "One question, in one sentence."},
            "default": {"type": "string", "description": "What you will do unless the boss says otherwise."}
        },
        "required": ["ask", "default"]
    })
);

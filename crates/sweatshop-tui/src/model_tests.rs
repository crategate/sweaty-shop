//! The model's tests. The first three are the hands off the keyboard proof.
//! They live beside `model.rs` because they reach into its private functions.

use super::*;
use sweatshop_core::event::{StopReason, Usage};

fn live() -> Live {
    let now = Instant::now();
    Live {
        threads: vec![Thread::new(AgentId::from("c-001"), "C-001", "glm-5.4", "high", now)],
        questions: Vec::new(),
        tray: Vec::new(),
        notice: None,
        info: Info {
            models: vec![("glm-5.4".into(), vec!["low".into(), "high".into()])],
            staff: vec![("chuma".into(), "Chuma".into(), "Shop Foreman".into())],
            shifts: vec![("shift-1".into(), "earlier".into())],
            project: "demo".into(),
            keys: Vec::new(),
            settings: Vec::new(),
        },
        shift: "shift-now".into(),
        private: false,
        landed: None,
        intake: None,
        proposal: None,
        plan: None,
        goal: None,
    }
}

fn model() -> Model {
    let dir = tempfile::tempdir().unwrap();
    let paths = sweatshop_core::config::Paths { config_dir: dir.path().to_path_buf(), ..sweatshop_core::config::Paths::detect() };
    let keymap = Keymap::load(&paths).unwrap();
    std::mem::forget(dir);
    Model::new(keymap, live(), Instant::now(), "solarized-light", "solarized-dark")
}

fn press(model: &mut Model, key: Key) -> Vec<Effect> {
    model.press(Input::Key(key), Instant::now())
}

fn type_text(model: &mut Model, text: &str) {
    for c in text.chars() {
        press(model, Key::Char(c));
    }
}

/// `<Space>` then a key.
fn leader(model: &mut Model, key: Key) -> Vec<Effect> {
    press(model, Key::Char(' '));
    press(model, key)
}

/// Everything only a key may change.
fn protected(model: &Model) -> (Mode, View, Focus, String, usize, Vec<Key>) {
    (model.boss.mode, model.boss.view, model.boss.focus, model.boss.composer.text.clone(), model.boss.composer.cursor, model.boss.pending.clone())
}

fn started() -> Event {
    Event::AgentStarted { agent: AgentId::from("c-001"), model: "glm-5.4".into(), effort: "high".into(), persona: 0.0 }
}

fn sign_off(id: &str) -> Event {
    Event::SignOff { id: id.into(), agent: AgentId::from("c-001"), tool: "bash".into(), title: "git push".into(), detail: "one-way door".into() }
}

/// A storm of every event kind, in a bad order, with ids repeating.
fn storm(seed: u64, rounds: usize) -> Vec<Event> {
    let mut x = seed | 1;
    let mut rand = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let agent = AgentId::from("c-001");
    (0..rounds)
        .map(|i| {
            let usage = Usage { input: 10, cached: 0, output: 5, estimated: false };
            match rand() % 13 {
                0 => Event::TextDelta { agent: agent.clone(), text: format!("chunk {i} ") },
                1 => Event::ReasoningDelta { agent: agent.clone(), text: "thinking ".into() },
                2 => Event::ToolArgsDelta { agent: agent.clone(), call: 0, text: "read {}".into() },
                3 => Event::Assistant {
                    id: format!("a{i}"),
                    agent: agent.clone(),
                    model: "glm-5.4".into(),
                    reasoning: "thinking ".into(),
                    text: format!("answer {i}"),
                    tool_calls: vec![],
                    usage,
                    stop: StopReason::Stop,
                },
                4 => Event::ToolResult { agent: agent.clone(), call_id: "c".into(), tool: "bash".into(), ok: rand() % 2 == 0, summary: "$ ls".into() },
                5 => Event::FileChange {
                    agent: agent.clone(),
                    call_id: "c".into(),
                    path: "/p/src/lib.rs".into(),
                    patch: "--- a/x\n+++ b/x\n".into(),
                    added: 2,
                    removed: 1,
                    checkpoint: None,
                    after: None,
                },
                6 => Event::AgentStarted { agent: agent.clone(), model: "glm-5.4".into(), effort: "high".into(), persona: 0.25 },
                7 => Event::AgentStopped { agent: agent.clone(), reason: if rand() % 4 == 0 { "stalled. No tokens".into() } else { "done".into() } },
                8 => Event::SignOff { id: format!("s{}", rand() % 3), agent: agent.clone(), tool: "bash".into(), title: "git push".into(), detail: "one-way door".into() },
                9 => Event::SignOffResolved { id: format!("s{}", rand() % 3), approved: rand() % 2 == 0 },
                10 => Event::Usage { agent: agent.clone(), provider: "zai".into(), model: "glm-5.4".into(), effort: "high".into(), usage, charge: Charge::credits(0.5) },
                11 => Event::Question { id: format!("q{}", rand() % 3), agent: agent.clone(), ask: "Does the ledger count a rerun?".into(), default: "Yes, as its own line".into() },
                _ => Event::Heartbeat { agent: AgentId::from(if rand() % 2 == 0 { "c-001" } else { "c-002" }) },
            }
        })
        .collect()
}

#[test]
fn an_async_storm_never_touches_the_boss() {
    let mut m = model();
    press(&mut m, Key::Char('i'));
    type_text(&mut m, "a giant prompt, half typed");
    let before = protected(&m);
    for event in storm(7, 20_000) {
        m.reduce(&event, Instant::now());
        assert_eq!(protected(&m), before, "an async event touched the boss on {event:?}");
    }
    assert!(!m.live.threads[0].blocks.is_empty(), "and the transcript still grew");
    assert!(m.live.threads[0].spent.credits > 0.0, "and the spend was counted");
    assert_eq!(m.live.threads.len(), 2, "an unknown agent got a row of its own");
    assert!(m.live.threads.iter().any(|t| t.blocks.iter().any(|b| matches!(b, Block::Question { .. }))), "and the storm raised questions");
}

fn question(agent: &str) -> Event {
    Event::Question { id: "q1".into(), agent: AgentId::from(agent), ask: "Does the ledger count a rerun?".into(), default: "Yes, as its own line".into() }
}

#[test]
fn a_raised_question_turns_the_row_and_never_stops_the_work() {
    let mut m = model();
    let now = Instant::now();
    m.reduce(&started(), now);
    m.reduce(&Event::AgentStarted { agent: AgentId::from("c-002"), model: "glm-5.4".into(), effort: "high".into(), persona: 0.0 }, now);
    assert_eq!(m.live.floor(), [0, 1], "two running rows sit by name");

    m.reduce(&question("c-002"), now);
    let asking = m.live.threads.iter().position(|t| t.agent.0 == "c-002").unwrap();
    let thread = &m.live.threads[asking];
    assert_eq!(thread.state.word(), "asking");
    assert!(thread.now.starts_with("asking. Does the ledger count a rerun?"), "{}", thread.now);
    assert!(matches!(thread.blocks.last(), Some(Block::Question { ask, default }) if ask == "Does the ledger count a rerun?" && default == "Yes, as its own line"));
    assert_eq!(m.live.floor(), [asking, 0], "a question sorts above plain running");
    // The work went on, so the boss still cannot send a second message or quit.
    assert!(thread.is_busy() && m.live.anyone_busy());
    assert!(m.live.tray.is_empty(), "a question is not a gate. Nothing waits on it");

    // The run ends and the row says so. The question stays in the thread.
    m.reduce(&Event::AgentStopped { agent: AgentId::from("c-002"), reason: "done".into() }, now);
    assert_eq!(m.live.threads[asking].state.word(), "done");
    assert!(matches!(m.live.threads[asking].blocks.last(), Some(Block::Question { .. })));

    // A question that lands after the run ended moves nothing.
    m.reduce(&question("c-002"), now);
    assert_eq!(m.live.threads[asking].state.word(), "done");

    // A new run starts clean.
    m.reduce(&started(), now);
    m.reduce(&question("c-001"), now);
    assert_eq!(m.live.threads[0].state.word(), "asking");
    m.reduce(&started(), now);
    assert_eq!(m.live.threads[0].state.word(), "running", "a fresh run does not inherit the last one's question");
}

#[test]
fn keys_and_events_interleaved_never_panic_and_only_keys_move_the_boss() {
    let mut m = model();
    let mut x = 99u64;
    let mut rand = move || {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (x >> 33) as usize
    };
    let keys = [
        Key::Char('i'),
        Key::Char('a'),
        Key::Esc,
        Key::Char(' '),
        Key::Char('c'),
        Key::Char(':'),
        Key::Char('w'),
        Key::Backspace,
        Key::Char('x'),
        Key::Up,
        Key::Down,
        Key::Ctrl('j'),
        Key::Ctrl('k'),
        Key::Char('j'),
        Key::Char('k'),
        Key::Enter,
        Key::Tab,
        Key::Left,
        Key::Char('G'),
        Key::Ctrl('t'),
    ];
    for event in storm(3, 6_000) {
        press(&mut m, keys[rand() % keys.len()]);
        let before = protected(&m);
        m.reduce(&event, Instant::now());
        assert_eq!(protected(&m), before, "an event changed the boss");
    }
    let later = Instant::now() + Duration::from_secs(9);
    m.press(Input::Tick(later), later);
    m.press(Input::Paste("late paste\n".into()), Instant::now());
}

#[test]
fn a_draft_is_never_lost_while_streaming() {
    let mut m = model();
    press(&mut m, Key::Char('i'));
    for event in storm(11, 3_000) {
        type_text(&mut m, "x");
        m.reduce(&event, Instant::now());
        press(&mut m, Key::Left);
        m.reduce(&Event::TextDelta { agent: AgentId::from("c-001"), text: "stream".into() }, Instant::now());
    }
    assert_eq!(m.boss.composer.text.len(), 3_000, "every typed character is still in the draft");
    assert_eq!(m.boss.mode, Mode::Insert);
}

#[test]
fn send_is_esc_then_enter_and_one_flag_flips_it() {
    let mut m = model();
    press(&mut m, Key::Char('i'));
    type_text(&mut m, "hello");
    press(&mut m, Key::Enter);
    assert_eq!(m.boss.composer.text, "hello\n", "Enter is a newline in INSERT");
    assert_eq!(m.boss.view, View::Desk, "and Enter never went anywhere else");
    assert!(m.press(Input::Key(Key::Esc), Instant::now()).is_empty());
    assert_eq!(m.boss.mode, Mode::Normal);
    let effects = press(&mut m, Key::Enter);
    assert_eq!(effects, vec![Effect::Send { agent: AgentId::from("c-001"), text: "hello\n".into() }, Effect::SaveDraft], "the emptied draft is saved too");
    assert!(m.boss.composer.is_empty());

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("keymap.toml"), "enter_sends = true\n").unwrap();
    let paths = sweatshop_core::config::Paths { config_dir: dir.path().to_path_buf(), ..sweatshop_core::config::Paths::detect() };
    let mut flipped = model();
    flipped.boss.keymap = Keymap::load(&paths).unwrap();
    press(&mut flipped, Key::Char('i'));
    type_text(&mut flipped, "hi");
    let effects = press(&mut flipped, Key::Enter);
    assert_eq!(&effects[..1], &[Effect::Send { agent: AgentId::from("c-001"), text: "hi".into() }], "with the flag on, Enter sends");
}

#[test]
fn a_paste_keeps_newlines_and_starts_writing_from_normal() {
    let mut m = model();
    let effects = m.press(Input::Paste("line one\nline two\n".into()), Instant::now());
    assert_eq!(effects, vec![Effect::SaveDraft]);
    assert_eq!(m.boss.mode, Mode::Insert);
    assert_eq!(m.boss.composer.text, "line one\nline two\n");
    assert!(m.press(Input::Key(Key::Esc), Instant::now()).is_empty(), "Esc only leaves insert");
    m.reduce(&started(), Instant::now());
    assert_eq!(m.boss.mode, Mode::Normal, "a starting agent does not change the mode");
}

#[test]
fn a_chord_waits_and_then_times_out() {
    let mut m = model();
    press(&mut m, Key::Char(' '));
    assert_eq!(m.boss.pending, vec![Key::Char(' ')]);
    assert!(m.boss.hints.iter().any(|(k, d)| k == "c" && d.contains("catwalk")), "the leader shows its hints at once");
    let later = Instant::now() + Duration::from_millis(400);
    m.press(Input::Tick(later), later);
    assert!(m.boss.pending.is_empty() && m.boss.hints.is_empty());
    press(&mut m, Key::Char('c'));
    assert_eq!(m.boss.view, View::Desk, "a timed out leader is dropped. c alone does nothing on the Desk");

    press(&mut m, Key::Char(' '));
    press(&mut m, Key::Char('c'));
    assert_eq!(m.boss.view, View::Catwalk);
}

#[test]
fn a_sign_off_queues_and_the_tray_answers_it() {
    let mut m = model();
    m.reduce(&started(), Instant::now());
    m.reduce(&sign_off("s1"), Instant::now());
    assert_eq!(m.live.tray.len(), 1);
    assert_eq!(m.live.threads[0].state, AgentState::NeedsYou);
    assert!(!m.boss.tray_open, "a sign-off queues. It never opens anything by itself");

    press(&mut m, Key::Char('i'));
    type_text(&mut m, "keep typing");
    assert!(!m.boss.tray_open, "and nothing covers the composer while the boss writes");
    assert_eq!(m.boss.composer.text, "keep typing");
    press(&mut m, Key::Esc);

    let _ = leader(&mut m, Key::Char('a'));
    assert!(m.boss.tray_open);
    assert_eq!(press(&mut m, Key::Char('y')), vec![Effect::Answer { id: "s1".into(), approved: true }]);
    assert!(m.live.tray.is_empty() && !m.boss.tray_open);
    m.reduce(&Event::SignOffResolved { id: "s1".into(), approved: true }, Instant::now());
    assert_eq!(m.live.threads[0].state, AgentState::Running);
}

#[test]
fn the_catwalk_opens_micromanage_and_esc_climbs_back() {
    let mut m = model();
    m.reduce(&started(), Instant::now());
    m.vp.tiles = vec![0];
    m.vp.tile_cols = 1;
    let _ = leader(&mut m, Key::Char('c'));
    assert_eq!(m.boss.view, View::Catwalk);
    press(&mut m, Key::Enter);
    assert_eq!(m.boss.view, View::Micromanage);
    assert_eq!(press(&mut m, Key::Char('x')), vec![Effect::Stop(AgentId::from("c-001"))]);
    press(&mut m, Key::Char(' '));
    assert!(m.boss.frozen.is_some(), "space freezes the view");
    press(&mut m, Key::Esc);
    assert_eq!(m.boss.view, View::Catwalk, "Esc climbs one level");
    press(&mut m, Key::Esc);
    assert_eq!(m.boss.view, View::Desk);
    assert_eq!(m.boss.mode, Mode::Normal);
}

#[test]
fn trouble_sorts_to_the_top_of_the_floor() {
    let mut m = model();
    let now = Instant::now();
    m.live.threads.push(Thread::new(AgentId::from("c-002"), "C-002", "glm-5.4", "high", now));
    m.live.threads.push(Thread::new(AgentId::from("c-003"), "C-003", "glm-5.4", "high", now));
    m.live.threads[1].state = AgentState::Running;
    m.live.threads[2].state = AgentState::NeedsYou;
    assert_eq!(m.live.floor(), vec![2, 1, 0]);
    assert_eq!(AgentState::NeedsYou.word(), "needs you");
    assert!(m.live.animating(now));
}

#[test]
fn commands_do_what_they_say_and_a_bad_one_is_named() {
    let mut m = model();
    press(&mut m, Key::Char(':'));
    assert_eq!(m.boss.mode, Mode::Command);
    type_text(&mut m, "effort low");
    press(&mut m, Key::Enter);
    assert_eq!(m.live.threads[0].effort, "low");
    assert_eq!(m.boss.mode, Mode::Normal);

    press(&mut m, Key::Char(':'));
    type_text(&mut m, "frobnicate");
    press(&mut m, Key::Enter);
    assert!(m.live.notice.as_ref().is_some_and(|(t, _)| t.contains("frobnicate")));

    press(&mut m, Key::Char(':'));
    press(&mut m, Key::Char('k'));
    press(&mut m, Key::Tab);
    assert_eq!(m.boss.command.text, ":keys ", "one candidate completes");
    press(&mut m, Key::Esc);

    press(&mut m, Key::Char(':'));
    type_text(&mut m, "agent chuma");
    press(&mut m, Key::Enter);
    assert_eq!(m.live.threads.len(), 2);
    assert_eq!(m.active().unwrap().name, "Chuma");

    press(&mut m, Key::Char('h'));
    assert_eq!(m.active().unwrap().name, "C-001", "h and l move between threads");
    press(&mut m, Key::Char('l'));
    assert_eq!(m.active().unwrap().name, "Chuma");
}

#[test]
fn a_busy_agent_takes_no_second_message_and_quit_names_who() {
    let mut m = model();
    m.reduce(&started(), Instant::now());
    press(&mut m, Key::Char('i'));
    type_text(&mut m, "second");
    press(&mut m, Key::Esc);
    assert!(press(&mut m, Key::Enter).is_empty());
    assert!(m.live.notice.as_ref().is_some_and(|(t, _)| t.contains("still working")));
    assert_eq!(m.boss.composer.text, "second", "the draft stays");
    assert!(press(&mut m, Key::Char('q')).is_empty(), "q refuses while someone works");
    assert_eq!(press(&mut m, Key::Char('x')), vec![Effect::Stop(AgentId::from("c-001"))]);
    assert!(press(&mut m, Key::Char('q')).is_empty(), "the stop is only asked for until the agent confirms it");
    m.reduce(&Event::AgentStopped { agent: AgentId::from("c-001"), reason: "stopped by the boss".into() }, Instant::now());
    assert_eq!(press(&mut m, Key::Char('q')), vec![Effect::Quit], "and quits once nobody is");
}

#[test]
fn a_picker_filters_and_picks() {
    let mut m = model();
    let _ = leader(&mut m, Key::Char('m'));
    type_text(&mut m, "zzz");
    press(&mut m, Key::Enter);
    assert!(m.boss.picker.is_none() && m.live.threads[0].model == "glm-5.4", "nothing matched, nothing changed");
    let _ = leader(&mut m, Key::Char('m'));
    type_text(&mut m, "5.4");
    press(&mut m, Key::Enter);
    assert_eq!(m.live.threads[0].model, "glm-5.4");
    let _ = leader(&mut m, Key::Char('w'));
    type_text(&mut m, "chu");
    press(&mut m, Key::Enter);
    assert_eq!(m.active().unwrap().name, "Chuma");
}

#[test]
fn fuzzy_picking_is_ordered_and_deterministic() {
    let items: Vec<(String, String)> =
        vec![("glm-5.4".into(), "".into()), ("glm-5.3".into(), "".into()), ("kimi-k3.1-pro".into(), "".into()), ("local-qwen35-4b".into(), "".into())];
    assert_eq!(fuzzy("", &items), vec![0, 1, 2, 3]);
    assert_eq!(&fuzzy("glm", &items)[..2], &[0, 1]);
    assert_eq!(fuzzy("k3", &items), vec![2]);
    assert!(fuzzy("zzz", &items).is_empty());
}

#[test]
fn a_message_shows_without_its_riding_sections_and_a_replay_adds_nothing() {
    assert_eq!(display("fix the bug\n\n## Project index\n\nrules\n\n## From the Bookshelf, may be stale\n\nx"), "fix the bug");
    assert_eq!(display("plain"), "plain");
    let mut m = model();
    let event = Event::User { id: "u1".into(), agent: AgentId::from("c-001"), text: "again".into(), shown: None };
    m.reduce(&event, Instant::now());
    m.reduce(&event, Instant::now());
    assert_eq!(m.live.threads[0].blocks.len(), 1);
}

#[test]
fn the_authoritative_turn_wins_over_the_deltas() {
    let mut m = model();
    m.reduce(&Event::TextDelta { agent: AgentId::from("c-001"), text: "half a sen".into() }, Instant::now());
    assert_eq!(m.live.threads[0].live_text, "half a sen");
    m.reduce(
        &Event::Assistant {
            id: "a1".into(),
            agent: AgentId::from("c-001"),
            model: "glm-5.4".into(),
            reasoning: String::new(),
            text: "half a sentence, whole".into(),
            tool_calls: vec![],
            usage: Usage::default(),
            stop: StopReason::Stop,
        },
        Instant::now(),
    );
    let thread = &m.live.threads[0];
    assert!(thread.live_text.is_empty());
    assert_eq!(thread.blocks, vec![Block::Assistant { text: "half a sentence, whole".into(), done: true }]);
}

#[test]
fn scrolling_leaves_follow_and_comes_back() {
    let mut m = model();
    m.vp.height = 10;
    m.vp.total = 50;
    press(&mut m, Key::Char('k'));
    assert!(!m.boss.follow);
    assert_eq!(m.boss.offset, 39);
    press(&mut m, Key::Ctrl('u'));
    assert_eq!(m.boss.offset, 34);
    press(&mut m, Key::Char('G'));
    assert!(m.boss.follow);
    assert!(m.press(Input::Key(Key::Char('g')), Instant::now()).is_empty(), "g g waits for its second key");
    press(&mut m, Key::Char('g'));
    assert_eq!(m.boss.offset, 0);
}

#[test]
fn worker_questions_resolve_only_on_boss_keys_and_survive_completion() {
    let mut m = model();
    let now = Instant::now();
    m.boss.composer.set("draft stays");
    m.reduce(&Event::AgentStarted { agent: "c-001".into(), model: "glm-5.4".into(), effort: "high".into(), persona: 0.0 }, now);
    m.reduce(&question("c-001"), now);
    m.reduce(&Event::AgentStopped { agent: "c-001".into(), reason: "done".into() }, now);
    assert_eq!(m.live.threads[0].state, AgentState::Done);
    assert!(m.live.threads[0].now.contains("1 question unresolved"));
    assert_eq!(m.live.unresolved_questions().count(), 1);
    assert!(!m.boss.questions_open, "events never open the view");

    press(&mut m, Key::Char(' '));
    press(&mut m, Key::Char('Q'));
    assert!(m.boss.questions_open);
    assert_eq!(m.boss.composer.text, "draft stays");
    let effects = press(&mut m, Key::Char('a'));
    assert_eq!(effects, vec![Effect::ResolveQuestion { id: "q1".into(), answer: "Yes, as its own line".into(), source: "boss_default".into() }]);
    m.reduce(&Event::QuestionResolved { id: "q1".into(), answer: "Yes, as its own line".into(), source: "boss_default".into(), at: "2026-12-12T00:00:00Z".into() }, now);
    assert_eq!(m.live.unresolved_questions().count(), 0);
    assert!(!m.live.threads[0].flags.contains(&"question".to_string()));
}

// ---- the second stage. Orders, questions, and the settings ----

use sweatshop_core::budget::Card;
use sweatshop_core::planning::{Goal, GoalStatus, Intake, Proposal, Question};
use sweatshop_core::router::Pick;
use sweatshop_core::workorder::{Ceiling, Check, Merge, Priced, Plan, Size, Stage, Status, WorkOrder};

fn order_units() -> Vec<sweatshop_core::workorder::Unit> {
    [("a", vec![]), ("b", vec!["a"]), ("c", vec![])]
        .into_iter()
        .map(|(id, deps)| sweatshop_core::workorder::Unit {
            id: id.into(),
            title: format!("Do {id}"),
            outcome: format!("{id} works"),
            check: Check::Command { argv: vec!["cargo".into(), "test".into()], cwd: ".".into() },
            files: vec![format!("src/{id}.rs")],
            depends_on: deps.into_iter().map(str::to_string).collect(),
            kind: "code".into(),
            size: Size::M,
            persona: 0.0,
            lead: "chuma".into(),
            polish: false,
            sensitive: false,
            context: Default::default(),
        })
        .collect()
}

fn proposal() -> Proposal {
    let order = WorkOrder { goal: "Ship the parser".into(), units: order_units(), ceiling: Ceiling { credits: 30.0, usd: 0.0, turns: 72, minutes: 60 }, merge: Merge::Ask, risks: vec!["A cycle in the grammar".into()] };
    let mut plan = Plan::new(order, Status::Waiting);
    let lines: Vec<Priced> = plan
        .order
        .units
        .iter()
        .map(|unit| Priced { unit: unit.id.clone(), stage: Stage::Work, who: String::new(), pick: Pick { model: "glm-5.4".into(), effort: "high".into(), pass: 0.9, usage: Default::default(), charge: Charge::credits(5.0), flags: vec![] } })
        .collect();
    plan.price_from(&lines);
    Proposal {
        brief: "Build a parser".into(),
        intake: Intake { goal: "Ship the parser".into(), ..Default::default() },
        plan,
        lines,
        card: Card { credits: 15.0, usd: 0.0, per_model: vec![], windows: vec![], night_credits: 7.5, pauses: vec![] },
    }
}

/// A chord, key after key.
fn chord(model: &mut Model, keys: &[Key]) -> Vec<Effect> {
    keys.iter().flat_map(|key| press(model, *key)).collect()
}

fn json(value: &impl serde::Serialize) -> serde_json::Value {
    serde_json::to_value(value).unwrap()
}

#[test]
fn a_priced_order_opens_on_a_key_trim_cascades_and_approves() {
    let mut m = model();
    let now = Instant::now();
    m.reduce(&Event::WorkOrder { json: json(&proposal()) }, now);
    assert!(m.live.proposal.is_some() && m.live.plan.is_none());
    assert!(!m.boss.order_open, "it never opens by itself");
    chord(&mut m, &[Key::Char(' '), Key::Char('g')]);
    assert!(m.boss.order_open && m.boss.view == View::Desk);
    // Dropping a drops everything that waits on it. c stands alone.
    chord(&mut m, &[Key::Char(' ')]);
    assert_eq!(m.boss.order_out, vec!["a".to_string(), "b".to_string()], "b waits on a. {:?}", m.boss.order_out);
    chord(&mut m, &[Key::Char('j')]);
    assert_eq!(m.boss.order_cursor, 1);
    // b cannot come back while a is out.
    chord(&mut m, &[Key::Char(' ')]);
    assert!(m.boss.order_out.contains(&"b".to_string()) && m.live.notice.is_some(), "a depends on a. {:?}", m.live.notice);
    chord(&mut m, &[Key::Char('k'), Key::Char(' ')]);
    assert!(m.boss.order_out.is_empty(), "a comes back first. {:?}", m.boss.order_out);
    assert_eq!(chord(&mut m, &[Key::Char('a')]), vec![Effect::ApproveOrder]);
    assert!(!m.boss.order_open && m.live.proposal.is_some(), "the runtime takes the proposal");
    // A running order is not trimmed.
    chord(&mut m, &[Key::Char(' '), Key::Char('g')]);
    m.live.proposal = None;
    m.live.plan = Some(proposal().plan);
    chord(&mut m, &[Key::Char(' ')]);
    assert!(m.boss.order_out.is_empty() && m.live.notice.as_ref().is_some_and(|(text, _)| text.contains("not trimmed")));
    assert_eq!(chord(&mut m, &[Key::Char('r')]), vec![], "a running order does not go back");
    assert_eq!(chord(&mut m, &[Key::Char('R')]), vec![Effect::ResumeSwarm]);
    // A unit that passed nothing is not ready to come back.
    chord(&mut m, &[Key::Char('m')]);
    assert!(m.live.notice.as_ref().is_some_and(|(text, _)| text.contains("not ready")), "{:?}", m.live.notice);
    chord(&mut m, &[Key::Esc]);
    assert!(!m.boss.order_open);
}

#[test]
fn a_plan_goes_back_with_a_note_typed_on_the_status_row() {
    let mut m = model();
    m.reduce(&Event::WorkOrder { json: json(&proposal()) }, Instant::now());
    chord(&mut m, &[Key::Char(' '), Key::Char('g'), Key::Char('r')]);
    assert!(m.boss.note.is_some() && m.boss.order_open);
    // Every key while the note is open is the note's. None of them touches the draft or the mode.
    chord(&mut m, &[Key::Char('i'), Key::Char(' '), Key::Char('p')]);
    assert_eq!(m.boss.note.as_ref().map(|note| note.text.clone()).as_deref(), Some("i p"));
    assert!(m.boss.composer.is_empty() && m.boss.mode == Mode::Normal && m.boss.order_open);
    assert_eq!(chord(&mut m, &[Key::Enter]), vec![Effect::RejectOrder { note: "i p".into() }]);
    assert!(m.boss.note.is_none());
    chord(&mut m, &[Key::Char('r'), Key::Esc]);
    assert!(m.boss.note.is_none(), "Esc drops the note");
}

fn asked() -> Intake {
    Intake {
        goal: "Ship the parser".into(),
        open_questions: vec![Question { id: "q1".into(), ask: "Which grammar?".into(), default: "EBNF".into(), answer: None }, Question { id: "q2".into(), ask: "Who reads it?".into(), default: "The CLI only".into(), answer: None }],
        ..Default::default()
    }
}

#[test]
fn questions_wait_for_the_boss_and_take_his_answers_or_every_default() {
    let mut m = model();
    let now = Instant::now();
    m.reduce(&Event::Intake { json: json(&asked()) }, now);
    assert!(!m.boss.clarity_open, "the questions never open the popup by themselves");
    chord(&mut m, &[Key::Char(' '), Key::Char('q')]);
    assert!(m.boss.clarity_open);
    chord(&mut m, &[Key::Char('j')]);
    assert_eq!(m.boss.clarity_cursor, 1);
    assert_eq!(chord(&mut m, &[Key::Char('a')]), vec![Effect::AnswerIntake { text: String::new() }], "every default, with no model call for the answers");
    assert!(!m.boss.clarity_open);
    // Or the questions drop into the draft, and the boss answers after each colon.
    chord(&mut m, &[Key::Char(' '), Key::Char('q'), Key::Char('r')]);
    assert_eq!(m.boss.composer.text, "q1: \nq2: \n");
    assert!(m.boss.mode == Mode::Insert && !m.boss.clarity_open);
    m.boss.composer.set("q1: PEG\nq2: \n");
    chord(&mut m, &[Key::Esc]);
    assert_eq!(m.boss.mode, Mode::Normal);
    let effects = chord(&mut m, &[Key::Char(' '), Key::Char('p')]);
    assert_eq!(effects, vec![Effect::AnswerIntake { text: "q1: PEG\nq2: \n".into() }, Effect::SaveDraft], "a draft with questions open is an answer");
    assert!(m.boss.composer.is_empty());
    // The runtime publishes the answered intake. With nothing open, the draft is a brief.
    let answered = sweatshop_core::planning::parse_reply("q1: PEG\nq2: the CLI\n", &asked()).unwrap();
    m.reduce(&Event::Intake { json: json(&answered) }, Instant::now());
    let effects = chord(&mut m, &[Key::Char(' '), Key::Char('p')]);
    assert!(effects.is_empty(), "nothing to plan is a notice and nothing else. {effects:?}");
    assert!(m.live.notice.as_ref().is_some_and(|(text, _)| text.contains("nothing to plan")));
    m.boss.composer.set("Build a parser");
    assert_eq!(chord(&mut m, &[Key::Char(' '), Key::Char('p')]), vec![Effect::StartPlan { brief: "Build a parser".into(), goal: false }, Effect::SaveDraft]);
}

#[test]
fn a_key_typed_in_settings_is_never_echoed_and_never_reaches_the_draft() {
    let mut m = model();
    m.live.info.keys = vec![KeyRow { label: "DeepSeek".into(), env: "DEEPSEEK_API_KEY".into(), source: Default::default() }];
    m.live.info.settings = vec![SettingRow { key: "shop.max_parallel".into(), name: "max_parallel".into(), value: "4".into(), what: "contractors at once".into() }];
    assert_eq!(chord(&mut m, &[Key::Char(' '), Key::Char(',')]).len(), 0);
    assert!(m.boss.settings_open && m.boss.mode == Mode::Normal);
    chord(&mut m, &[Key::Enter]);
    assert!(m.boss.settings_edit.as_ref().is_some_and(|entry| entry.key && entry.name == "DEEPSEEK_API_KEY"));
    // While a key is being typed, every key belongs to the box. Not one of them is a command.
    let secret: Vec<Key> = "sk-live-1234567890".chars().map(Key::Char).collect();
    for key in &secret {
        m.press(Input::Key(*key), Instant::now());
    }
    assert_eq!(m.boss.settings_edit.as_ref().map(|entry| entry.buffer.text.clone()).as_deref(), Some("sk-live-1234567890"));
    assert!(m.boss.composer.is_empty(), "the draft never holds a key");
    assert_eq!(m.boss.mode, Mode::Normal);
    assert!(m.boss.command_history.is_empty() && m.live.threads[0].blocks.is_empty(), "no block, no command, no history holds it");
    assert_eq!(chord(&mut m, &[Key::Enter]), vec![Effect::SetKey { name: "DEEPSEEK_API_KEY".into(), value: "sk-live-1234567890".into() }]);
    assert!(m.boss.settings_edit.is_none() && m.boss.composer.is_empty());
    // A blank key clears it. Esc drops whatever was typed.
    chord(&mut m, &[Key::Enter, Key::Esc]);
    assert!(m.boss.settings_edit.is_none());
    chord(&mut m, &[Key::Enter]);
    "sk-nope".chars().for_each(|c| {
        m.press(Input::Key(Key::Char(c)), Instant::now());
    });
    chord(&mut m, &[Key::Esc]);
    assert!(m.boss.settings_edit.is_none() && m.boss.composer.is_empty());
    // A setting starts from its current value.
    chord(&mut m, &[Key::Char('j'), Key::Enter]);
    assert!(m.boss.settings_edit.as_ref().is_some_and(|entry| !entry.key && entry.name == "shop.max_parallel" && entry.buffer.text == "4"));
    chord(&mut m, &[Key::Backspace, Key::Char('9'), Key::Enter]);
    assert!(m.boss.settings_open, "the popup stays for the next change");
    chord(&mut m, &[Key::Esc]);
    assert!(!m.boss.settings_open);
}

#[test]
fn a_setting_comes_back_as_an_effect_and_nothing_else_moves() {
    let mut m = model();
    m.live.info.settings = vec![SettingRow { key: "cheatsheet.mode".into(), name: "mode".into(), value: "window".into(), what: "".into() }];
    chord(&mut m, &[Key::Char(' '), Key::Char(','), Key::Enter]);
    m.boss.settings_edit.as_mut().unwrap().buffer.set("popup");
    assert_eq!(chord(&mut m, &[Key::Enter]), vec![Effect::SetSetting { key: "cheatsheet.mode".into(), value: "popup".into() }]);
    // In INSERT, the chord is text and the popup stays shut.
    let mut m = model();
    chord(&mut m, &[Key::Char('i')]);
    chord(&mut m, &[Key::Char(' '), Key::Char(',')]);
    assert_eq!(m.boss.composer.text, " ,");
    assert!(!m.boss.settings_open && m.boss.mode == Mode::Insert);
}

#[test]
fn the_goal_goes_round_until_its_check_passes() {
    let mut m = model();
    let mut goal = Goal::new("Ship the parser");
    goal.round = 1;
    goal.check = Some(Check::Command { argv: vec!["cargo".into(), "test".into()], cwd: ".".into() });
    m.live.goal = Some(goal);
    let mut ran = proposal();
    ran.plan.status = Status::Done;
    m.live.plan = Some(ran.plan);
    let effects = m.goal_landed(Some((false, "3 tests failed".into())));
    assert!(matches!(effects.as_slice(), [Effect::NextRound { goal, .. }] if goal.round == 2 && goal.status == GoalStatus::Checking));
    assert!(m.live.goal.is_none(), "the next event carries it back in");
    assert!(m.live.notice.as_ref().is_some_and(|(text, _)| text.contains("did not pass")));
    m.live.goal = Some(Goal::new("x"));
    let effects = m.goal_landed(Some((true, String::new())));
    assert!(matches!(effects.as_slice(), [Effect::RecordGoal(goal)] if goal.status == GoalStatus::Done));
    let effects = m.goal_landed(None);
    assert!(effects.is_empty() && m.live.goal.is_none(), "no goal, nothing to land");
}

#[test]
fn snapshots_reduce_into_the_live_half_and_never_touch_the_boss() {
    let mut m = model();
    m.boss.mode = Mode::Insert;
    m.boss.composer.insert("half typed");
    let before_cursor = m.boss.cursor;
    let now = Instant::now();
    m.reduce(&Event::Intake { json: json(&asked()) }, now);
    m.reduce(&Event::WorkOrder { json: json(&proposal()) }, now);
    assert!(m.live.intake.is_some() && m.live.proposal.is_some());
    let mut running = proposal();
    running.plan.status = Status::Running;
    m.reduce(&Event::WorkOrder { json: json(&running.plan) }, now);
    assert!(m.live.plan.is_some() && m.live.proposal.is_none(), "a running order leaves nothing waiting");
    // A proposal that is already running is a plan, and not a thing waiting.
    m.live.proposal = Some(proposal());
    m.reduce(&Event::WorkOrder { json: json(&running) }, now);
    assert!(m.live.plan.is_some() && m.live.proposal.is_none());
    assert_eq!(m.live.plan.as_ref().unwrap().estimated.credits, 15.0, "the order carries its estimate through a snapshot");
    m.reduce(&Event::WorkOrder { json: serde_json::json!({"nonsense": true}) }, now);
    assert!(m.live.plan.is_some(), "a snapshot nobody can read changes nothing");
    m.reduce(&Event::Goal { json: json(&Goal::new("Ship it")) }, now);
    assert_eq!(m.live.goal.as_ref().map(|goal| goal.objective.as_str()), Some("Ship it"));
    assert_eq!(m.boss.composer.text, "half typed");
    assert!(m.boss.mode == Mode::Insert && !m.boss.order_open && !m.boss.clarity_open && m.boss.cursor == before_cursor);
}

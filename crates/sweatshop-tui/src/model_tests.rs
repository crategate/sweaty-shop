//! The model's tests. The first three are the hands off the keyboard proof.
//! They live beside `model.rs` because they reach into its private functions.

use super::*;
use sweatshop_core::event::{StopReason, Usage};

fn live() -> Live {
    let now = Instant::now();
    Live {
        threads: vec![Thread::new(AgentId::from("c-001"), "C-001", "glm-5.4", "high", now)],
        tray: Vec::new(),
        notice: None,
        info: Info {
            models: vec![("glm-5.4".into(), vec!["low".into(), "high".into()])],
            staff: vec![("kim".into(), "Kim".into(), "Shop Foreman".into())],
            shifts: vec![("shift-1".into(), "earlier".into())],
            project: "demo".into(),
        },
        shift: "shift-now".into(),
        private: false,
        landed: None,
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
            match rand() % 12 {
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
    type_text(&mut m, "agent kim");
    press(&mut m, Key::Enter);
    assert_eq!(m.live.threads.len(), 2);
    assert_eq!(m.active().unwrap().name, "Kim");

    press(&mut m, Key::Char('h'));
    assert_eq!(m.active().unwrap().name, "C-001", "h and l move between threads");
    press(&mut m, Key::Char('l'));
    assert_eq!(m.active().unwrap().name, "Kim");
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
    type_text(&mut m, "ki");
    press(&mut m, Key::Enter);
    assert_eq!(m.active().unwrap().name, "Kim");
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
    let event = Event::User { id: "u1".into(), agent: AgentId::from("c-001"), text: "again".into() };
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

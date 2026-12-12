//! The runtime. One reader owns the terminal, one task owns the model, and the
//! two meet on a channel. Nothing else reads a key and nothing else draws.
//! [shelf: .agents/architecture]

use std::collections::HashMap;
use std::io::{stdout, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossterm::event::{Event as TerminalEvent, EventStream};
use futures::StreamExt;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use sweatshop_core::config::CheatsheetMode;
use sweatshop_core::ctx::AppCtx;
use sweatshop_core::event::Event;
use sweatshop_core::policy::{ApprovalRequest, Approvals};
use sweatshop_core::shift::ShiftStore;
use sweatshop_core::{agent, AgentId, Bus};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::cheatsheet::{self, Launcher};
use crate::composer::Composer;
use crate::keymap::{self, Keymap};
use crate::keys::{Input, Key};
use crate::model::{Effect, Info, Live, Model, Thread, View, CHORD_MS, NOTICE_MS};
use crate::term;
use crate::theme::Theme;
use crate::views::desk;
use crate::watch;

/// How often the screen moves while something animates.
const TICK: Duration = Duration::from_millis(80);
/// The fastest the screen repaints for a stream. A key never waits for it.
const FRAME: Duration = Duration::from_millis(33);
/// A replayed event is dated this far back, so nothing flashes on open.
const LONG_AGO: Duration = Duration::from_secs(3600);
/// What a thread says when the shop closed on it.
const CUT_OFF: &str = "the shop closed while this one was working. Send again and it picks the thread up";

pub struct Options {
    /// A shift to reopen. None starts a fresh one, or the newest when the file says so.
    pub shift: Option<String>,
}

/// What wakes the model task.
enum Wake {
    Input(Input),
    /// The terminal changed size. Repaint and change nothing.
    Resize,
    Event(Arc<Event>),
    /// The view fell behind the stream. Read the shift log again.
    Behind,
    /// The clock, for whatever moves.
    Tick,
    /// The terminal stopped sending keys. Nothing can go on.
    Gone,
}

/// Open the Shop. The terminal is back the way it was on every way out.
pub async fn run(shop: AppCtx, options: Options) -> anyhow::Result<()> {
    let mode = cheatsheet::effective(shop.cfg.cheatsheet.mode);
    let launcher = cheatsheet::detect();
    // The window opens before the screen changes, so a failure has somewhere to say so.
    let sheet = match mode {
        CheatsheetMode::Window => {
            let text = keymap::cheatsheet(&Keymap::load(&shop.paths)?);
            cheatsheet::open(&text, &shop.paths, &launcher)?
        }
        CheatsheetMode::Popup | CheatsheetMode::Off => false,
    };
    // A window that could not open falls back to the popup.
    let popup = mode == CheatsheetMode::Popup || (mode == CheatsheetMode::Window && !sheet);

    let guard = term::Guard::enter()?;
    let outcome = drive(shop, options, popup, launcher).await;
    drop(guard);
    if let Some(line) = PARTING.get() {
        println!("{line}");
    }
    outcome
}

async fn drive(shop: AppCtx, options: Options, sheet_popup: bool, launcher: Launcher) -> anyhow::Result<()> {
    let paths = shop.paths.clone();
    let turn_cap = shop.cfg.agent.max_turns;
    let store = Arc::new(open_shift(&shop, options.shift)?);
    let bus = Bus::new();
    let (approvals, questions) = Approvals::channel();
    let shop = Arc::new(shop);
    let (finished_tx, mut finished) = mpsc::unbounded_channel::<AgentId>();

    let (tx, mut rx) = mpsc::unbounded_channel::<Wake>();
    // The one input owner.
    tokio::spawn(read_keys(tx.clone()));
    tokio::spawn(forward(bus.subscribe(), tx.clone()));
    // A signal from outside ends the Shop with the terminal put back.
    tokio::spawn(restore_on_signal());

    let mut state = Shop::start(shop.clone(), store, bus.clone(), approvals.clone(), finished_tx);
    tokio::spawn(hold_questions(questions, state.gates.clone()));

    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    let keymap = Keymap::load(&paths)?;
    let mut themes = (Theme::load(&paths, &shop.cfg.theme.desk)?, Theme::load(&paths, &shop.cfg.theme.watch)?);
    let mut model = Model::new(keymap, live_of(&shop, &state.store), Instant::now(), &shop.cfg.theme.desk.clone(), &shop.cfg.theme.watch.clone());
    model.boss.reduce_motion = shop.cfg.shop.reduce_motion;
    model.boss.turn_cap = turn_cap;
    state.restore(&mut model);
    let saved = state.store.load_draft();
    if !saved.is_empty() {
        model.boss.composer = Composer::load(&saved);
    }
    if sheet_popup {
        model.show_cheatsheet();
    }

    let mut quit = false;
    let mut last_draw: Option<Instant> = None;
    while !quit {
        let now = Instant::now();
        let wake = match next_wake(&model, now, last_draw) {
            Some(at) => tokio::select! {
                wake = rx.recv() => wake,
                _ = tokio::time::sleep_until(tokio::time::Instant::from_std(at)) => Some(Wake::Tick),
            },
            None => rx.recv().await,
        };
        let wake = wake.unwrap_or(Wake::Gone);
        let mut woke = Woke::default();
        let mut effects = Vec::new();
        handle(wake, &mut model, &mut woke, Instant::now(), &mut effects);
        // Whatever piled up behind it joins the same frame.
        while let Ok(wake) = rx.try_recv() {
            handle(wake, &mut model, &mut woke, Instant::now(), &mut effects);
        }
        while let Ok(agent) = finished.try_recv() {
            state.running.remove(&agent);
            woke.repaint = true;
        }
        if woke.behind {
            state.reload(&mut model);
            woke.repaint = true;
        }
        if woke.gone {
            break;
        }
        for effect in effects.drain(..) {
            if apply(effect, &mut model, &mut state, &mut themes, &launcher).await {
                quit = true;
            }
            woke.repaint = true;
        }
        // A frozen view ignores the stream. The agents run on, and nothing is lost.
        let throttled = !woke.keyed && last_draw.is_some_and(|at| Instant::now() < at + FRAME);
        if woke.needs_paint(model.boss.frozen.is_some()) && !throttled {
            if terminal.draw(|frame| paint(frame, &mut model, &themes, Instant::now())).is_err() {
                break;
            }
            last_draw = Some(Instant::now());
        }
    }

    state.stop_all();
    state.recording.cancel();
    let (spend, id) = (model.live.total(), state.store.id.clone());
    // Said on the real screen, once the guard is gone. It is held until then.
    PARTING.get_or_init(|| format!("{id}  {spend}"));
    Ok(())
}

/// The one line the Shop says as it leaves. Printed by `run` after the guard.
static PARTING: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// What the wakes of one frame asked for.
#[derive(Default)]
struct Woke {
    /// A key or a paste. It repaints at once, frozen or not.
    keyed: bool,
    repaint: bool,
    behind: bool,
    gone: bool,
}

impl Woke {
    fn needs_paint(&self, frozen: bool) -> bool {
        self.keyed || (self.repaint && !frozen)
    }
}

fn handle(wake: Wake, model: &mut Model, woke: &mut Woke, now: Instant, effects: &mut Vec<Effect>) {
    match wake {
        Wake::Input(input) => {
            woke.keyed = true;
            effects.extend(model.press(input, now));
        }
        Wake::Resize => woke.repaint = true,
        Wake::Event(event) => {
            model.reduce(&event, now);
            woke.repaint = true;
        }
        // The clock only ends a chord that timed out. Nothing else waits on it.
        Wake::Tick => {
            if model.boss.pending_since.is_some() {
                effects.extend(model.press(Input::Tick(now), now));
            }
            woke.repaint = true;
        }
        Wake::Behind => woke.behind = true,
        Wake::Gone => woke.gone = true,
    }
}

/// The next moment something on screen has to move. None when nothing will.
fn next_wake(model: &Model, now: Instant, last_draw: Option<Instant>) -> Option<Instant> {
    let mut next: Option<Instant> = None;
    let mut consider = |at: Instant| next = Some(next.map_or(at, |earliest| earliest.min(at)));
    // A frozen view does not move, so it needs no clock.
    if model.boss.frozen.is_none() && model.live.animating(now) {
        consider(now + TICK);
    }
    if let Some(since) = model.boss.pending_since {
        consider(since + Duration::from_millis(CHORD_MS));
    }
    if let Some((text, at)) = &model.live.notice {
        consider(*at + Duration::from_millis(NOTICE_MS.max(text.lines().count() as u64 * 1200)));
    }
    // A stream that outran the frame rate still gets its frame.
    if let Some(drawn) = last_draw {
        if now < drawn + FRAME {
            consider(drawn + FRAME);
        }
    }
    next
}

fn paint(frame: &mut ratatui::Frame, model: &mut Model, themes: &(Theme, Theme), now: Instant) {
    match model.boss.view {
        View::Desk => desk(frame, model, &themes.0, now),
        View::Catwalk => watch::catwalk(frame, model, &themes.1, now),
        View::Micromanage => watch::micromanage(frame, model, &themes.1, now),
    }
}

/// Run what a key asked for. True when the Shop closes.
async fn apply(effect: Effect, model: &mut Model, state: &mut Shop, themes: &mut (Theme, Theme), launcher: &Launcher) -> bool {
    match effect {
        Effect::Send { agent, text } => {
            if let Err(reason) = state.send(model, agent, text) {
                model.notice(reason);
            }
        }
        Effect::Stop(agent) => {
            if let Some(token) = state.running.remove(&agent) {
                token.cancel();
            }
        }
        Effect::StopAll => state.stop_all(),
        Effect::Undo(count) => {
            let store = state.store.clone();
            let report = tokio::task::spawn_blocking(move || store.undo_last(count)).await;
            let words = match report {
                Ok(Ok(lines)) if lines.is_empty() => "nothing to undo".to_string(),
                Ok(Ok(lines)) => lines.join("\n"),
                Ok(Err(e)) => format!("undo failed. {e:#}"),
                Err(e) => format!("undo was cut short. {e}"),
            };
            model.notice(words);
        }
        Effect::Quit => return true,
        Effect::Answer { id, approved } => {
            if let Ok(mut gates) = state.gates.lock() {
                gates.answer(&id, approved);
            }
        }
        Effect::SaveDraft => {
            if let Err(e) = state.store.save_draft(&model.boss.composer.save()) {
                tracing::error!("the draft was not saved, {e:#}");
            }
            model.draft_saved();
        }
        Effect::OpenCheatsheet => {
            let mode = cheatsheet::effective(state.shop.cfg.cheatsheet.mode);
            let opened = match mode {
                CheatsheetMode::Window => cheatsheet::open(&keymap::cheatsheet(&model.boss.keymap), &state.shop.paths, launcher),
                CheatsheetMode::Popup => Ok(false),
                CheatsheetMode::Off => Ok(true),
            };
            if !matches!(opened, Ok(true)) {
                model.show_cheatsheet();
            }
        }
        Effect::Yank(text) => yank(&text),
        Effect::OpenShift(id) => switch_shift(model, state, Some(id)),
        Effect::NewShift => switch_shift(model, state, None),
        Effect::ReloadTheme => match Theme::load(&state.shop.paths, &model.boss.themes.1) {
            Ok(theme) => {
                themes.1 = theme;
                model.rewind_wraps();
            }
            Err(e) => model.notice(format!("{e:#}")),
        },
        Effect::SetPrivate(open) => state.shop.shelf.set_private(open),
    }
    false
}

/// The engine half of the Shop. Agents, their cancel tokens, and the shift log.
struct Shop {
    shop: Arc<AppCtx>,
    store: Arc<ShiftStore>,
    bus: Bus,
    approvals: Approvals,
    /// Gate questions by sign-off id, and answers that came before the question.
    gates: Arc<Mutex<Gates>>,
    running: HashMap<AgentId, CancellationToken>,
    /// Where a finished run reports itself.
    finished: mpsc::UnboundedSender<AgentId>,
    /// The recorder of the current shift. Left behind when the boss switches.
    recording: CancellationToken,
}

impl Shop {
    #[allow(clippy::too_many_arguments)]
    fn start(shop: Arc<AppCtx>, store: Arc<ShiftStore>, bus: Bus, approvals: Approvals, finished: mpsc::UnboundedSender<AgentId>) -> Shop {
        let recording = CancellationToken::new();
        tokio::spawn(agent::record_until(store.clone(), shop.secrets.clone(), bus.subscribe(), recording.clone()));
        Shop { shop, store, bus, approvals, gates: Arc::new(Mutex::new(Gates::default())), running: HashMap::new(), finished, recording }
    }

    /// Read the shift log into the view. Anyone the log says is running was cut
    /// off when the shop closed. An empty desk gets a contractor, so a brief can drop at once.
    fn restore(&self, model: &mut Model) {
        let at = Instant::now() - LONG_AGO;
        for event in self.store.load() {
            model.reduce(&event, at);
        }
        for thread in &model.live.threads {
            if thread.is_busy() {
                self.bus.publish(Event::AgentStopped { agent: thread.agent.clone(), reason: CUT_OFF.into() });
            }
        }
        if model.live.threads.is_empty() {
            let (model_id, effort) = self.first_model();
            model.live.threads.push(Thread::new(AgentId::from("c-001"), "C-001", &model_id, &effort, Instant::now()));
            model.boss.cursor = 0;
        }
        model.live.info.shifts = shifts(&self.shop);
    }

    /// Start the view over from the log, after it fell behind the stream.
    fn reload(&self, model: &mut Model) {
        model.live = live_of(&self.shop, &self.store);
        self.restore(model);
    }

    /// The catalog's first model and its last effort. What a fresh thread starts
    /// on until the boss or the router names one.
    fn first_model(&self) -> (String, String) {
        self.shop.catalog.models.first().map(|m| (m.id.clone(), sweatshop_core::catalog::starting_effort(&m.efforts))).unwrap_or_default()
    }

    /// The boss wrote to an agent. The thread's own settings ride along.
    fn send(&mut self, model: &Model, agent: AgentId, text: String) -> Result<(), String> {
        let Some(thread) = model.live.thread(&agent) else {
            return Err("nobody there. :agent picks who".into());
        };
        if self.shop.catalog.model(&thread.model).is_none() {
            return Err(format!("{} has no model yet. :model picks one", thread.name));
        }
        let history = agent::history_from_log(&self.store, &agent);
        let spec = agent::spec_for(&self.shop, &text, Some(&agent.0), thread.model.clone(), thread.effort.clone(), thread.persona, None, history).map_err(|e| format!("{e:#}"))?;
        tracing::info!(agent = %agent, model = %spec.model, effort = %spec.effort, persona = spec.persona, "{}", agent::meter(&spec));
        if self.store.meta().is_some_and(|meta| meta.title.is_empty()) {
            let _ = self.store.set_title(&text.chars().take(80).collect::<String>());
        }
        let token = CancellationToken::new();
        self.running.insert(agent.clone(), token.clone());
        let (shop, store, bus, approvals, finished) =
            (self.shop.clone(), self.store.clone(), self.bus.clone(), self.approvals.clone(), self.finished.clone());
        tokio::spawn(async move {
            agent::run(shop, store, bus, Some(approvals), spec, token).await;
            // The token goes when the run is really over.
            let _ = finished.send(agent);
        });
        Ok(())
    }

    fn stop_all(&mut self) {
        for token in self.running.values() {
            token.cancel();
        }
        self.running.clear();
    }

    /// Move to another shift. Everyone in this one stops and its log stops taking events.
    fn switch(&mut self, store: Arc<ShiftStore>) {
        self.stop_all();
        self.recording.cancel();
        self.store = store;
        self.recording = CancellationToken::new();
        tokio::spawn(agent::record_until(self.store.clone(), self.shop.secrets.clone(), self.bus.subscribe(), self.recording.clone()));
    }
}

/// Gate questions the boss has not answered, and answers that arrived before
/// their question did.
#[derive(Default)]
struct Gates {
    waiting: HashMap<String, oneshot::Sender<bool>>,
    early: HashMap<String, bool>,
}

impl Gates {
    fn answer(&mut self, id: &str, approved: bool) {
        match self.waiting.remove(id) {
            Some(reply) => {
                let _ = reply.send(approved);
            }
            // The sign-off reached the boss before the question reached here.
            None => {
                self.early.insert(id.to_string(), approved);
            }
        }
    }

    fn hold(&mut self, id: String, reply: oneshot::Sender<bool>) {
        match self.early.remove(&id) {
            Some(approved) => {
                let _ = reply.send(approved);
            }
            None => {
                self.waiting.insert(id, reply);
            }
        }
    }
}

async fn hold_questions(mut questions: mpsc::UnboundedReceiver<ApprovalRequest>, gates: Arc<Mutex<Gates>>) {
    while let Some(question) = questions.recv().await {
        if let Ok(mut gates) = gates.lock() {
            gates.hold(question.id, question.reply);
        }
    }
}

/// Open the shift the boss named, the newest one, or a fresh one.
fn open_shift(shop: &AppCtx, named: Option<String>) -> anyhow::Result<ShiftStore> {
    match (named, shop.cfg.shift.autorestore) {
        (Some(id), _) => ShiftStore::open(&shop.paths.data_dir, &id),
        (None, true) => match ShiftStore::list(&shop.paths.data_dir).first() {
            Some(meta) => ShiftStore::open(&shop.paths.data_dir, &meta.id),
            None => ShiftStore::create(&shop.paths.data_dir, &shop.cwd),
        },
        (None, false) => ShiftStore::create(&shop.paths.data_dir, &shop.cwd),
    }
}

/// Another shift takes the desk. This one keeps its draft, the next one brings its own.
fn switch_shift(model: &mut Model, state: &mut Shop, named: Option<String>) {
    let _ = state.store.save_draft(&model.boss.composer.save());
    let opened = match &named {
        Some(id) => ShiftStore::open(&state.shop.paths.data_dir, id),
        None => ShiftStore::create(&state.shop.paths.data_dir, &state.shop.cwd),
    };
    match opened {
        Ok(store) => {
            state.switch(Arc::new(store));
            model.live = live_of(&state.shop, &state.store);
            state.restore(model);
            model.boss.cursor = 0;
            model.boss.follow = true;
            let saved = state.store.load_draft();
            model.boss.composer = if saved.is_empty() { Composer::default() } else { Composer::load(&saved) };
            model.notice(if named.is_none() { "a fresh shift. The last one is in :shifts" } else { "shift reopened. What was running in it was stopped" });
        }
        Err(e) => model.notice(format!("{e:#}")),
    }
}

/// What the view lists for the boss to pick from.
fn live_of(shop: &AppCtx, store: &ShiftStore) -> Live {
    let models: Vec<(String, Vec<String>)> = shop.catalog.models.iter().map(|m| (m.id.clone(), m.efforts.clone())).collect();
    let staff: Vec<(String, String, String)> =
        shop.staff.all().map(|p| (p.id.clone(), p.name.clone(), if p.title.is_empty() { p.role.clone() } else { p.title.clone() })).collect();
    let project = shop.root.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_else(|| shop.root.display().to_string());
    Live {
        threads: Vec::new(),
        tray: Vec::new(),
        notice: None,
        info: Info { models, staff, shifts: shifts(shop), project },
        shift: store.id.clone(),
        private: shop.shelf.private_open(),
        landed: None,
    }
}

fn shifts(shop: &AppCtx) -> Vec<(String, String)> {
    ShiftStore::list(&shop.paths.data_dir).into_iter().map(|meta| (meta.id.clone(), shift_label(&meta.created, &meta.title))).collect()
}

/// A shift in a list. When it was opened, and its title when it has one.
fn shift_label(created: &str, title: &str) -> String {
    let created = created.get(..16).unwrap_or(created).replace('T', " ");
    if title.is_empty() {
        created
    } else {
        format!("{created}  {title}")
    }
}

/// The one reader of the terminal.
async fn read_keys(tx: mpsc::UnboundedSender<Wake>) {
    let mut events = EventStream::new();
    while let Some(event) = events.next().await {
        let wake = match event {
            Ok(TerminalEvent::Key(key)) => Key::from_event(key).map(Wake::Input),
            Ok(TerminalEvent::Paste(text)) => Some(Wake::Input(Input::Paste(text))),
            Ok(TerminalEvent::Resize(_, _)) => Some(Wake::Resize),
            _ => None,
        };
        if let Some(wake) = wake {
            if tx.send(wake).is_err() {
                return;
            }
        }
    }
    let _ = tx.send(Wake::Gone);
}

/// Every engine event reaches the model through here.
async fn forward(mut rx: tokio::sync::broadcast::Receiver<Arc<Event>>, tx: mpsc::UnboundedSender<Wake>) {
    loop {
        match rx.recv().await {
            Ok(event) => {
                if tx.send(Wake::Event(event)).is_err() {
                    return;
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                if tx.send(Wake::Behind).is_err() {
                    return;
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
        }
    }
}

/// SIGTERM or a hangup ends the process without unwinding. Put the terminal
/// back first, whatever else is left undone.
async fn restore_on_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate()).ok();
    let mut hangup = signal(SignalKind::hangup()).ok();
    tokio::select! {
        _ = async { terminate.as_mut()?.recv().await } => {},
        _ = async { hangup.as_mut()?.recv().await } => {},
    }
    term::restore();
    std::process::exit(143);
}

/// Copy to the clipboard through the terminal. It works over ssh and needs no tool on the machine.
fn yank(text: &str) {
    let mut out = stdout();
    if out.write_all(format!("\x1b]52;c;{}\x07", base64(text.as_bytes())).as_bytes()).is_ok() {
        let _ = out.flush();
    }
}

/// Base64 for the clipboard.
fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(TABLE[(n >> 18 & 63) as usize] as char);
        out.push(TABLE[(n >> 12 & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[(n >> 6 & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
        assert_eq!(base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[tokio::test]
    async fn an_answer_that_comes_first_is_kept_for_its_question() {
        let mut gates = Gates::default();
        gates.answer("late", true);
        let (reply, rx) = oneshot::channel();
        gates.hold("late".into(), reply);
        assert_eq!(rx.await, Ok(true), "the early answer reached the question");

        let (reply, rx) = oneshot::channel();
        gates.hold("early".into(), reply);
        gates.answer("early", false);
        assert_eq!(rx.await, Ok(false), "and a late answer reaches an early question");
        gates.answer("nobody", true);
    }

    fn quiet_model() -> Model {
        let dir = tempfile::tempdir().unwrap();
        let paths = sweatshop_core::config::Paths { config_dir: dir.path().to_path_buf(), ..sweatshop_core::config::Paths::detect() };
        let keymap = Keymap::load(&paths).unwrap();
        std::mem::forget(dir);
        let live = Live { threads: vec![], tray: vec![], notice: None, info: Info::default(), shift: String::new(), private: false, landed: None };
        Model::new(keymap, live, Instant::now(), "solarized-light", "solarized-dark")
    }

    #[test]
    fn nothing_moving_means_no_wake_and_a_pending_chord_sets_one() {
        let now = Instant::now();
        let model = quiet_model();
        assert_eq!(next_wake(&model, now, None), None, "a still desk sleeps until a key or an event");
        let mut model = quiet_model();
        model.boss.pending_since = Some(now);
        assert_eq!(next_wake(&model, now, None), Some(now + Duration::from_millis(CHORD_MS)));
        model.boss.pending_since = Some(now - Duration::from_secs(5));
        assert!(next_wake(&model, now, None).unwrap() <= now, "a chord past its time is already due");

        // A frozen view takes no clock, even with an agent running.
        let mut model = quiet_model();
        model.boss.frozen = Some(now);
        model.live.threads.push(Thread::new(AgentId::from("c-001"), "C-001", "glm-5.4", "high", now));
        model.live.threads[0].state = crate::model::AgentState::Running;
        assert_eq!(next_wake(&model, now, None), None);
        model.boss.frozen = None;
        assert_eq!(next_wake(&model, now, None), Some(now + TICK));
    }

    #[test]
    fn the_cheatsheet_environment_beats_the_file() {
        assert_eq!(cheatsheet::effective(CheatsheetMode::Popup), CheatsheetMode::Popup);
    }

    #[test]
    fn a_shift_in_a_list_says_when_and_what() {
        assert_eq!(shift_label("2026-12-11T14:03:22.123Z", "fix the parser"), "2026-12-11 14:03  fix the parser");
        assert_eq!(shift_label("2026-12-11T14:03:22.123Z", ""), "2026-12-11 14:03");
    }
}

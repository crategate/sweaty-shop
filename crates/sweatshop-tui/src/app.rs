//! The runtime. One reader owns the terminal, one task owns the model, and the
//! two meet on a channel. Nothing else reads a key and nothing else draws.
//! [shelf: sweaty-shop/build/architecture]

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
use sweatshop_core::workorder::{Priced, Plan, Status as OrderStatus};
use sweatshop_core::{agent, planning, router, secrets, swarm, workorder, AgentId, Bus};
use sweatshop_core::planning::{Goal, GoalStatus, Intake};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::cheatsheet::{self, Launcher};
use crate::composer::Composer;
use crate::keymap::{self, Keymap};
use crate::keys::{Input, Key};
use crate::model::{Effect, Info, KeyRow, Live, Mode, Model, SettingRow, Thread, View, CHORD_MS, NOTICE_MS};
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
    /// A brief comes back into an empty draft. Only when the boss writes nothing.
    Draft(String),
    /// The swarm finished with an order.
    SwarmDone,
    /// A goal's check ran, or there was none to run.
    GoalChecked(Option<(bool, String)>),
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

    let mut state = Shop::start(shop.clone(), store, bus.clone(), approvals.clone(), finished_tx, tx.clone());
    tokio::spawn(hold_questions(questions, state.gates.clone()));

    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    let keymap = Keymap::load(&paths)?;
    let mut themes = (Theme::load(&paths, &shop.cfg.theme.desk)?, Theme::load(&paths, &shop.cfg.theme.watch)?);
    let mut model = Model::new(keymap, live_of(&shop, &state.store), Instant::now(), &shop.cfg.theme.desk.clone(), &shop.cfg.theme.watch.clone());
    model.boss.reduce_motion = shop.cfg.shop.reduce_motion;
    model.boss.turn_cap = turn_cap;
    state.restore(&mut model);
    model.live.info.keys = key_rows(&shop);
    model.live.info.settings = setting_rows(shop.tune());
    let saved = state.store.load_draft();
    if !saved.is_empty() {
        model.boss.composer = Composer::load(&saved);
    }
    if sheet_popup {
        model.show_cheatsheet();
    }

    // The first paint waits for nothing. A desk that is already there is a desk that works.
    terminal.draw(|frame| paint(frame, &mut model, &themes, Instant::now()))?;
    let mut last_draw: Option<Instant> = Some(Instant::now());
    // A frame the throttle held back. Only then does the clock tick again on its own.
    let mut held = false;
    let mut quit = false;
    while !quit {
        let now = Instant::now();
        let wake = match next_wake(&model, now, held.then_some(last_draw).flatten()) {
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
            state.tasks.remove(&agent);
            woke.repaint = true;
        }
        if woke.behind {
            state.reload(&mut model);
            woke.repaint = true;
        }
        if woke.gone {
            break;
        }
        // A plan under the auto approve ceiling runs without asking. The boss set the ceiling.
        if woke.order_arrived {
            let ceiling = state.shop.tune().auto_approve_credits;
            if let Some(proposal) = model.live.proposal.as_ref() {
                if ceiling > 0.0 && proposal.card.credits <= ceiling && proposal.card.usd == 0.0 {
                    model.notice(format!("Under the auto approve ceiling of {ceiling} credits, so it runs without asking"));
                    effects.push(Effect::ApproveOrder);
                }
            }
        }
        while !effects.is_empty() {
            let effect = effects.remove(0);
            if apply(effect, &mut model, &mut state, &mut themes, &launcher, &mut effects).await {
                quit = true;
            }
            woke.repaint = true;
        }
        // A frozen view ignores the stream. The agents run on, and nothing is lost.
        let throttled = !woke.keyed && last_draw.is_some_and(|at| Instant::now() < at + FRAME);
        if woke.needs_paint(model.boss.frozen.is_some()) {
            if throttled {
                // It waits for the next frame, and the clock is set for it above.
                held = true;
            } else {
                if terminal.draw(|frame| paint(frame, &mut model, &themes, Instant::now())).is_err() {
                    break;
                }
                last_draw = Some(Instant::now());
                held = false;
            }
        }
    }

    if let Err(error) = state.close_current().await {
        tracing::error!("shift closeout failed: {error:#}");
    }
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
    /// A priced order just arrived and is waiting.
    order_arrived: bool,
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
            woke.order_arrived |= matches!(event.as_ref(), Event::WorkOrder { .. });
            model.reduce(&event, now);
            woke.repaint = true;
        }
        Wake::Draft(text) => {
            // Back into the draft, only when the boss writes nothing and nothing is there.
            if model.boss.mode == Mode::Normal && model.boss.composer.is_empty() {
                model.boss.composer.set(&text);
                effects.push(Effect::SaveDraft);
                woke.repaint = true;
            }
        }
        // These need the engine half. They come back as effects.
        Wake::SwarmDone => effects.push(Effect::SwarmGone),
        Wake::GoalChecked(result) => effects.push(Effect::GoalChecked(result)),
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
    // A frame that was held back gets the next one. A still desk gets no clock at all.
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

/// Run what a key asked for. True when the Shop closes. Anything a step needs
/// next goes into `more` and runs after it.
#[allow(clippy::too_many_arguments)]
async fn apply(effect: Effect, model: &mut Model, state: &mut Shop, themes: &mut (Theme, Theme), launcher: &Launcher, more: &mut Vec<Effect>) -> bool {
    match effect {
        Effect::StartPlan { brief, goal } => {
            let Some(foreman) = state.shop.staff.foreman() else {
                model.notice("planning needs a staff profile with role foreman; configure a roster book or use a contractor");
                return false;
            };
            let (id, name) = (foreman.id.clone(), foreman.name.clone());
            let first = state.first_model();
            model.watch_foreman(&id, &name, first);
            state.start_plan(brief, goal);
        }
        Effect::AnswerIntake { text } => state.answer(text),
        Effect::ResolveQuestion { id, answer, source } => {
            state.bus.publish(Event::QuestionResolved { id, answer, source, at: sweatshop_core::shift::now() });
        }
        Effect::ApproveOrder => state.approve(model).await,
        Effect::RejectOrder { note } => state.reject(model, note),
        Effect::MergeUnit(index) => state.merge(model, index).await,
        Effect::ResumeSwarm => state.resume(model).await,
        Effect::StopSwarm => state.halt_swarm(),
        Effect::SetKey { name, value } => state.set_key(model, &name, &value),
        Effect::SetSetting { key, value } => state.set_setting(model, &key, &value),
        Effect::CheckGoal { argv, cwd } => state.check_goal(argv, cwd),
        Effect::SwarmGone => {
            state.swarm = None;
            match model.live.goal.as_ref().and_then(|goal| goal.check.clone()) {
                Some(workorder::Check::Command { argv, cwd }) => state.check_goal(argv, cwd),
                _ => more.push(Effect::GoalChecked(None)),
            }
        }
        Effect::GoalChecked(result) => more.extend(model.goal_landed(result)),
        Effect::RecordGoal(goal) => {
            state.bus.publish(Event::Goal { json: serde_json::to_value(&goal).unwrap_or_default() });
        }
        Effect::NextRound { brief, goal } => {
            state.bus.publish(Event::Goal { json: serde_json::to_value(&goal).unwrap_or_default() });
            state.next_round(brief, goal);
        }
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
        Effect::OpenShift(id) => switch_shift(model, state, Some(id)).await,
        Effect::NewShift => switch_shift(model, state, None).await,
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
    tasks: HashMap<AgentId, tokio::task::JoinHandle<()>>,
    swarm_tasks: Vec<tokio::task::JoinHandle<()>>,
    /// Where a finished run reports itself.
    finished: mpsc::UnboundedSender<AgentId>,
    /// The recorder of the current shift. Left behind when the boss switches.
    recording: CancellationToken,
    recorder: Option<tokio::task::JoinHandle<()>>,
    /// The swarm running the approved order, when one is.
    swarm: Option<Running>,
    /// Every priced line of the order in play.
    lines: Vec<Priced>,
    /// Chuma's work on a brief, between the boss's answers.
    pipeline: Option<Pipeline>,
    /// Where a task asks the loop for its next step.
    wake: mpsc::UnboundedSender<Wake>,
}

/// A swarm that is running the approved order.
struct Running {
    token: CancellationToken,
    commands: mpsc::UnboundedSender<swarm::Command>,
}

/// Chuma's work on a brief, between the boss's answers.
#[derive(Clone)]
struct Pipeline {
    brief: String,
    intake: Option<Intake>,
    /// What the boss said in his own words.
    reply: String,
    round: u8,
    goal: Option<Goal>,
}

impl Shop {
    #[allow(clippy::too_many_arguments)]
    fn start(shop: Arc<AppCtx>, store: Arc<ShiftStore>, bus: Bus, approvals: Approvals, finished: mpsc::UnboundedSender<AgentId>, wake: mpsc::UnboundedSender<Wake>) -> Shop {
        let recording = CancellationToken::new();
        let recorder = Some(tokio::spawn(agent::record_until(store.clone(), shop.secrets.clone(), bus.subscribe(), recording.clone())));
        Shop { shop, store, bus, approvals, gates: Arc::new(Mutex::new(Gates::default())), running: HashMap::new(), tasks: HashMap::new(), swarm_tasks: Vec::new(), finished, recording, recorder, swarm: None, lines: Vec::new(), pipeline: None, wake }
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

    /// The catalog's first model and its starting effort. What a fresh thread starts
    /// on until the boss or the router names one.
    pub fn first_model(&self) -> (String, String) {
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
        let done_agent = agent.clone();
        let task = tokio::spawn(async move {
            agent::run(shop, store, bus, Some(approvals), spec, token).await;
            // The token goes when the run is really over.
            let _ = finished.send(done_agent);
        });
        self.tasks.insert(agent, task);
        Ok(())
    }

    fn stop_all(&mut self) {
        for token in self.running.values() {
            token.cancel();
        }
        self.running.clear();
        self.halt_swarm();
    }

    /// Stop the swarm and everyone in it. The order keeps its place for a restart.
    fn halt_swarm(&mut self) {
        if let Some(running) = self.swarm.take() {
            running.token.cancel();
        }
    }

    async fn close_current(&mut self) -> anyhow::Result<()> {
        self.stop_all();
        let tasks = std::mem::take(&mut self.tasks);
        for (_, task) in tasks {
            let _ = task.await;
        }
        for task in std::mem::take(&mut self.swarm_tasks) {
            let _ = task.await;
        }
        self.recording.cancel();
        if let Some(recorder) = self.recorder.take() {
            recorder.await?;
        }
        let shop = self.shop.clone();
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            let book = sweatshop_core::memory::default_book(&shop.cwd, &shop.cfg.bookshelf_dir());
            sweatshop_core::memory::roll(&store, &shop.cfg.bookshelf_dir(), &shop.secrets, &book)
        }).await??;
        Ok(())
    }

    /// Move to another shift. Everyone in this one stops and its log stops taking events.
    async fn switch(&mut self, store: Arc<ShiftStore>) {
        if let Err(error) = self.close_current().await {
            tracing::error!("shift closeout failed: {error:#}");
        }
        self.store = store;
        self.recording = CancellationToken::new();
        self.recorder = Some(tokio::spawn(agent::record_until(self.store.clone(), self.shop.secrets.clone(), self.bus.subscribe(), self.recording.clone())));
    }
}

/// Everything the second stage asks of the runtime. Plans, orders, the swarm,
/// goals, and the settings.
impl Shop {
    fn foreman(&self) -> Option<AgentId> {
        self.shop.staff.foreman().map(|profile| AgentId::from(profile.id.as_str()))
    }

    #[allow(clippy::type_complexity)]
    fn parts(&self) -> (Arc<AppCtx>, Arc<ShiftStore>, Bus, Approvals, mpsc::UnboundedSender<AgentId>, mpsc::UnboundedSender<Wake>) {
        (self.shop.clone(), self.store.clone(), self.bus.clone(), self.approvals.clone(), self.finished.clone(), self.wake.clone())
    }

    /// Chuma reads a brief. A goal is one objective kept alive across rounds.
    fn start_plan(&mut self, brief: String, goal: bool) {
        if self.foreman().is_none() {
            self.bus.publish(Event::Notice { text: "planning needs a staff profile with role foreman; configure a roster book or use a contractor".into() });
            return;
        }
        if self.running.contains_key(&self.foreman().unwrap_or_else(|| AgentId::from("foreman"))) {
            return;
        }
        let (brief, goal) = if goal {
            let mut goal = Goal::new(&brief);
            goal.round = 1;
            (format!("{brief}\n\nThis is a goal. Make the first entry of done_checks one shell command anyone can run to tell the whole goal is finished."), Some(goal))
        } else {
            (brief, None)
        };
        let pipe = Pipeline { brief, intake: None, reply: String::new(), round: 0, goal };
        self.pipeline = Some(pipe.clone());
        self.read(pipe);
    }

    fn next_round(&mut self, brief: String, goal: Goal) {
        if self.running.contains_key(&self.foreman().unwrap_or_else(|| AgentId::from("foreman"))) {
            return;
        }
        let pipe = Pipeline { brief, intake: None, reply: String::new(), round: 0, goal: Some(goal) };
        self.pipeline = Some(pipe.clone());
        self.read(pipe);
    }

    fn read(&mut self, pipe: Pipeline) {
        let Some(foreman) = self.foreman() else {
            self.bus.publish(Event::Notice { text: "planning needs a staff profile with role foreman".into() });
            return;
        };
        let token = CancellationToken::new();
        self.running.insert(foreman.clone(), token.clone());
        let (shop, store, bus, approvals, finished, wake) = self.parts();
        tokio::spawn(async move {
            let previous = pipe.intake.clone().map(|intake| (intake, pipe.reply.clone()));
            let got = planning::read(&shop, &store, &bus, &pipe.brief, previous.as_ref().map(|(intake, reply)| (intake, reply.as_str())), pipe.round, token.child_token()).await;
            let intake = match got {
                Ok(intake) => intake,
                Err(why) => {
                    bus.publish(Event::Notice { text: why });
                    let _ = finished.send(foreman.clone());
                    return;
                }
            };
            bus.publish(Event::Intake { json: serde_json::to_value(&intake).unwrap_or_default() });
            let pipe = Pipeline { intake: Some(intake.clone()), ..pipe };
            match planning::gate(&intake, pipe.round) {
                planning::Gate::Small => {
                    bus.publish(Event::Notice { text: "Chuma calls this a small ask, with no plan to write. It is back in the draft. Send it as it is".into() });
                    let brief = pipe.brief.split("\n\nThis is a goal.").next().unwrap_or(&pipe.brief).to_string();
                    let _ = wake.send(Wake::Draft(brief));
                }
                planning::Gate::Ask => {
                    bus.publish(Event::Notice { text: format!("Chuma asks {} things about the brief. Each one carries his default", intake.open().len()) });
                }
                planning::Gate::Ready => writing(shop, store, bus, approvals, pipe, token.child_token()).await,
            }
            let _ = finished.send(foreman.clone());
        });
    }

    /// The questions are answered. Chuma writes the order.
    fn write(&mut self, pipe: Pipeline) {
        let Some(foreman) = self.foreman() else {
            self.bus.publish(Event::Notice { text: "planning needs a staff profile with role foreman".into() });
            return;
        };
        let token = CancellationToken::new();
        self.running.insert(foreman.clone(), token.clone());
        let (shop, store, bus, approvals, finished, _) = self.parts();
        tokio::spawn(async move {
            writing(shop, store, bus, approvals, pipe, token).await;
            let _ = finished.send(foreman.clone());
        });
    }

    /// The boss answered, in the template or with every default taken.
    fn answer(&mut self, text: String) {
        let Some(mut pipe) = self.pipeline.take() else { return };
        let Some(intake) = pipe.intake.clone() else {
            self.pipeline = Some(pipe);
            return;
        };
        let closed = if text.trim().is_empty() { Some(intake.clone()) } else { planning::parse_reply(&text, &intake) };
        let Some(mut answered) = closed else {
            // Free words. Chuma reads them.
            pipe.round += 1;
            pipe.reply = text;
            self.pipeline = Some(pipe.clone());
            self.read(pipe);
            return;
        };
        // A question left blank takes its default, and so does every one left open.
        for question in &mut answered.open_questions {
            if question.answer.is_none() {
                question.answer = Some(question.default.clone());
            }
        }
        self.bus.publish(Event::Intake { json: serde_json::to_value(&answered).unwrap_or_default() });
        pipe.intake = Some(answered);
        self.pipeline = Some(pipe.clone());
        self.write(pipe);
    }

    /// The plan went back with a note. Chuma writes it again with the note in front of him.
    fn reject(&mut self, model: &mut Model, note: String) {
        let Some(proposal) = model.live.proposal.take() else { return };
        self.bus.publish(Event::Notice { text: "The plan went back to Chuma with your note".into() });
        let brief = format!("{}\n\n## The boss sent the last plan back\n\n{note}\n\nWrite it again with that in mind.", proposal.brief);
        let pipe = Pipeline { brief, intake: Some(proposal.intake), reply: note, round: 0, goal: None };
        self.pipeline = Some(pipe.clone());
        self.write(pipe);
    }

    /// The boss approved. Only the units he kept run.
    async fn approve(&mut self, model: &mut Model) {
        let Some(proposal) = model.live.proposal.take() else { return };
        let kept: Vec<usize> = (0..proposal.plan.order.units.len()).filter(|at| !model.boss.order_out.iter().any(|id| *id == proposal.plan.order.units[*at].id)).collect();
        if kept.is_empty() {
            model.notice("every unit is out. Nothing is left to run");
            model.live.proposal = Some(proposal);
            return;
        }
        let mut plan = proposal.plan.clone();
        plan.order.units = kept.iter().map(|at| proposal.plan.order.units[*at].clone()).collect();
        plan.progress = kept.iter().map(|at| proposal.plan.progress[*at].clone()).collect();
        let lines: Vec<Priced> = proposal.lines.iter().filter(|line| plan.order.units.iter().any(|unit| unit.id == line.unit)).cloned().collect();
        plan.price_from(&lines);
        plan.status = OrderStatus::Approved;
        model.boss.order_out.clear();
        self.launch(model, plan, lines).await;
    }

    /// Start the order again where it stands.
    async fn resume(&mut self, model: &mut Model) {
        let Some(mut plan) = model.live.plan.clone() else { return };
        plan.status = OrderStatus::Approved;
        let lines = if self.lines.is_empty() { self.price(&plan.order).await } else { self.lines.clone() };
        self.launch(model, plan, lines).await;
    }

    async fn launch(&mut self, model: &mut Model, plan: Plan, lines: Vec<Priced>) {
        let token = CancellationToken::new();
        let started = swarm::start(self.shop.clone(), self.store.clone(), self.bus.clone(), plan, lines.clone(), token.clone()).await;
        match started {
            Ok(handle) => {
                self.lines = lines;
                self.swarm = Some(Running { token, commands: handle.commands });
                let wake = self.wake.clone();
                let task = tokio::spawn(async move {
                    match handle.done.await {
                        Ok(_) => {
                            let _ = wake.send(Wake::SwarmDone);
                        }
                        Err(e) => tracing::error!("the swarm task ended early, {e}"),
                    }
                });
                self.swarm_tasks.push(task);
            }
            Err(why) => model.notice(format!("the swarm could not start. {why}")),
        }
    }

    /// Price an order again, for one that came back with a shift.
    async fn price(&self, order: &workorder::WorkOrder) -> Vec<Priced> {
        let at = chrono::Utc::now();
        let spent = self.shop.ledger.window(at - chrono::Duration::hours(5));
        let blocked = router::blocked(&self.shop).await;
        let results = self.shop.results.all();
        planning::price(order, &planning::Market { catalog: &self.shop.catalog, rules: &self.shop.router, staff: &self.shop.staff, results: &results, ledger: &self.shop.ledger, spent: &spent, blocked: &blocked, at }).unwrap_or_default()
    }

    /// Bring one accepted unit back. A running swarm does it. A stopped one is asked directly.
    async fn merge(&mut self, model: &mut Model, index: usize) {
        if let Some(running) = &self.swarm {
            let _ = running.commands.send(swarm::Command::Merge(index));
            return;
        }
        let Some(mut plan) = model.live.plan.clone() else { return };
        let (shop, bus) = (self.shop.clone(), self.bus.clone());
        tokio::spawn(async move {
            match swarm::merge_unit(&shop, &mut plan, index).await {
                Ok(_) => {
                    bus.publish(Event::WorkOrder { json: serde_json::to_value(&plan).unwrap_or_default() });
                }
                Err(why) => bus.publish(Event::Notice { text: why }),
            }
        });
    }

    /// Run the goal's check where the boss stands.
    fn check_goal(&self, argv: Vec<String>, cwd: String) {
        let (shop, wake) = (self.shop.clone(), self.wake.clone());
        let timeout = Duration::from_secs(shop.cfg.shell.max_timeout_secs.max(5));
        tokio::spawn(async move {
            let checked = swarm::check(&shop.root, &cwd, &argv, timeout).await;
            let _ = wake.send(Wake::GoalChecked(Some((checked.ok, checked.output))));
        });
    }

    /// A key swapped. It goes into the key file and into this process, and nowhere else.
    fn set_key(&mut self, model: &mut Model, name: &str, value: &str) {
        match secrets::set(name, value) {
            Ok(()) => {
                self.shop.swap_key(name, value);
                model.live.info.keys = key_rows(&self.shop);
                model.notice(if value.is_empty() {
                    format!("{name} cleared in the key file")
                } else {
                    format!("{name} saved to the key file. Model keys take effect now. Jev and Brave take effect at the next launch. An exported variable in your shell still wins at launch")
                });
            }
            Err(e) => model.notice(format!("the key was not saved. {e}")),
        }
    }

    /// A setting changed. It is written to the boss's own file and takes effect at once.
    fn set_setting(&mut self, model: &mut Model, key: &str, value: &str) {
        let paths = self.shop.paths.clone();
        let saved = sweatshop_core::config::set_user(&paths, key, value).and_then(|_| sweatshop_core::config::load_shop_config(&paths));
        match saved {
            Ok(cfg) => {
                self.shop.retune(|tune| *tune = cfg.tune());
                model.boss.reduce_motion = cfg.shop.reduce_motion;
                model.live.info.settings = setting_rows(self.shop.tune());
                model.notice(format!("{key} is {value}"));
            }
            Err(e) => model.notice(format!("{e:#}")),
        }
    }
}

/// Chuma writes the order. The harness validates it, prices it, caps it, and puts
/// it in front of the boss. A plan that still fails validation never gets there.
async fn writing(shop: Arc<AppCtx>, store: Arc<ShiftStore>, bus: Bus, approvals: Approvals, pipe: Pipeline, token: CancellationToken) {
    let Some(intake) = pipe.intake.clone() else { return };
    let written = planning::write(&shop, &store, &bus, Some(approvals), &pipe.brief, &intake, token).await;
    let order = match written {
        Ok(order) => order,
        Err(why) => {
            bus.publish(Event::Notice { text: why });
            return;
        }
    };
    let report = workorder::validate(&order, &shop.router.known(), &shop.staff);
    if !report.is_clear() {
        let named: Vec<String> = report.problems.iter().take(3).map(|problem| problem.text.clone()).collect();
        bus.publish(Event::Notice { text: format!("The plan still has {} problems after one repair. {}. Chuma's thread has the rest", report.problems.len(), named.join(". ")) });
        return;
    }
    let at = chrono::Utc::now();
    let spent = shop.ledger.window(at - chrono::Duration::hours(5));
    let blocked = router::blocked(&shop).await;
    let results = shop.results.all();
    let market = planning::Market { catalog: &shop.catalog, rules: &shop.router, staff: &shop.staff, results: &results, ledger: &shop.ledger, spent: &spent, blocked: &blocked, at };
    let proposal = match planning::propose(&pipe.brief, intake, order, &market, shop.cfg.agent.max_turns, shop.cfg.agent.overrun_ratio) {
        Ok(proposal) => proposal,
        Err(why) => {
            bus.publish(Event::Notice { text: format!("The order could not be priced. {why}") });
            return;
        }
    };
    // A goal takes its check from the intake, and a ceiling of three rounds of this estimate.
    if let Some(mut goal) = pipe.goal {
        goal.status = GoalStatus::Running;
        if goal.check.is_none() {
            goal.check = Goal::take_check(&proposal.intake);
        }
        if goal.ceiling.credits == 0.0 && goal.ceiling.usd == 0.0 {
            let rounds = planning::GOAL_ROUNDS as f64;
            goal.ceiling = workorder::Ceiling { credits: proposal.card.credits * rounds, usd: proposal.card.usd * rounds, turns: 0, minutes: 0 };
        }
        bus.publish(Event::Goal { json: serde_json::to_value(&goal).unwrap_or_default() });
    }
    bus.publish(Event::WorkOrder { json: serde_json::to_value(&proposal).unwrap_or_default() });
    bus.publish(Event::Notice { text: format!("The work order is priced at {:.3} credits and waits for you", proposal.card.credits) });
}

/// Every key the Shop can take. Providers first, then the tools.
fn key_rows(shop: &AppCtx) -> Vec<KeyRow> {
    let mut rows: Vec<KeyRow> = shop
        .catalog
        .providers
        .iter()
        .filter(|provider| !provider.api_key_env.is_empty())
        .map(|provider| KeyRow { label: provider.label.clone(), env: provider.api_key_env.clone(), source: secrets::Secrets::shell_or_file(&provider.api_key_env) })
        .collect();
    for (label, env) in [("Jev", shop.cfg.jev.key_env.as_str()), ("Brave Search", shop.cfg.web.brave_key_env.as_str())] {
        if !env.is_empty() && !rows.iter().any(|row| row.env == env) {
            rows.push(KeyRow { label: label.into(), env: env.to_string(), source: secrets::Secrets::shell_or_file(env) });
        }
    }
    rows
}

/// The settings the popup can change, as they stand.
fn setting_rows(tune: sweatshop_core::config::Tune) -> Vec<SettingRow> {
    sweatshop_core::config::tunables(&tune)
        .into_iter()
        .map(|(key, value, what)| SettingRow { key: key.to_string(), name: key.split_once('.').map_or(key, |(_, field)| field).to_string(), value, what: what.to_string() })
        .collect()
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
async fn switch_shift(model: &mut Model, state: &mut Shop, named: Option<String>) {
    let _ = state.store.save_draft(&model.boss.composer.save());
    let opened = match &named {
        Some(id) => ShiftStore::open(&state.shop.paths.data_dir, id),
        None => ShiftStore::create(&state.shop.paths.data_dir, &state.shop.cwd),
    };
    match opened {
        Ok(store) => {
            state.switch(Arc::new(store)).await;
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
        questions: Vec::new(),
        tray: Vec::new(),
        notice: None,
        info: Info { models, staff, shifts: shifts(shop), project, keys: key_rows(shop), settings: setting_rows(shop.tune()) },
        shift: store.id.clone(),
        private: shop.shelf.private_open(),
        landed: None,
        intake: None,
        proposal: None,
        plan: None,
        goal: None,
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
        let live = Live { threads: vec![], questions: vec![], tray: vec![], notice: None, info: Info::default(), shift: String::new(), private: false, landed: None, intake: None, proposal: None, plan: None, goal: None };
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

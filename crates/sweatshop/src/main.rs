use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;

use clap::{Parser, Subcommand};
use sweatshop_core::ctx::AppCtx;
use sweatshop_core::event::Event;
use sweatshop_core::kim::Proposal;

use anyhow::Context;
use sweatshop_core::workorder::{self, Plan, Status};
use sweatshop_core::{agent, kim, ping, router, shift, swarm, Bus};
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(name = "sweatshop", version, about = "Sweaty Shop. A local first, keyboard only, vim mode agent harness.")]
struct Cli {
    /// Reopen a shift by its id
    #[arg(long, global = true)]
    shift: Option<String>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// The desk. The Shop itself, and what runs with no subcommand
    Desk,
    /// One live call per configured model and one to Jev
    Models {
        #[command(subcommand)]
        cmd: ModelsCmd,
    },
    /// Headless single agent. Prints the stream to stdout
    Run {
        /// The prompt
        prompt: Vec<String>,
        /// Model id from models.toml
        #[arg(long)]
        model: Option<String>,
        /// low, high, or max
        #[arg(long)]
        effort: Option<String>,
        /// A staff id such as kim, a number for a contractor, or a contractor by default
        #[arg(long)]
        agent: Option<String>,
        /// Persona weight for this run, 0.0 to 1.0
        #[arg(long, default_value_t = 0.0)]
        persona: f64,
        #[arg(long)]
        max_turns: Option<u32>,
        /// Open the private bookshelf books for this run
        #[arg(long)]
        private: bool,
    },
    /// Put back the last file changes of a shift. A file the boss touched since is left alone
    Undo {
        #[arg(long)]
        shift: String,
        /// How many changes to put back, newest first
        #[arg(long, default_value_t = 1)]
        last: usize,
    },
    /// List shifts, newest first
    Shifts,
    /// The hotkey cheatsheet on its own
    Keys,
    /// Take a brief through the clarity gate and write a priced work order
    Plan {
        /// The brief
        brief: Vec<String>,
        /// Take every default and ask nothing
        #[arg(long)]
        yes: bool,
        /// Check a saved order instead of writing one
        #[arg(long)]
        validate: Option<PathBuf>,
    },
    /// Run a saved work order through the swarm and print the report
    Order {
        /// The order `sweatshop plan` wrote
        file: PathBuf,
    },
}

#[derive(Subcommand)]
enum ModelsCmd {
    /// Call every configured model once
    Ping,
    /// List configured models and their credit multipliers
    List,
}

/// Logs go to a file. stdout belongs to the TUI. The guard must live as long
/// as the process or buffered lines are lost.
fn init_logging(dir: &std::path::Path) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let _ = std::fs::create_dir_all(dir);
    let file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("sweatshop.log")).ok()?;
    let (writer, guard) = tracing_appender::non_blocking(std::io::BufWriter::new(file));
    let filter = std::env::var("SWEATSHOP_LOG").unwrap_or_else(|_| "info".into());
    let _ = tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(writer).try_init();
    Some(guard)
}

/// A page or a model can hand back escape codes. None of them reach the terminal.
fn safe(text: &str) -> String {
    text.chars().filter(|c| matches!(c, '\n' | '\t' | '\r') || !c.is_control()).collect()
}

fn dim(text: &str) -> String {
    if std::io::stdout().is_terminal() {
        format!("\x1b[2m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

#[allow(clippy::too_many_arguments)]
async fn headless_run(
    ctx: AppCtx,
    prompt: Vec<String>,
    model: String,
    effort: String,
    who: Option<String>,
    persona: f64,
    max_turns: Option<u32>,
    private: bool,
) -> anyhow::Result<()> {
    let text = prompt.join(" ");
    if text.trim().is_empty() {
        anyhow::bail!("run needs a prompt");
    }
    ctx.shelf.set_private(private);
    let shop = Arc::new(ctx);
    let store = Arc::new(shift::ShiftStore::create(&shop.paths.data_dir, &shop.cwd)?);
    store.set_title(&text.chars().take(80).collect::<String>())?;
    let bus = Bus::new();
    let mut rx = bus.subscribe();
    tokio::spawn(agent::record(store.clone(), shop.secrets.clone(), bus.subscribe()));

    // In headless mode nobody can answer a gate, so every gate is a refusal.
    let spec = agent::spec_for(&shop, &text, who.as_deref(), model, effort, persona, max_turns, Vec::new())?;
    eprintln!("{} {} on {} at {}, {}", dim(&spec.agent.0), dim(&agent::meter(&spec)), dim(&spec.model), dim(&spec.effort), dim(&format!("persona {persona}")));
    let token = CancellationToken::new();
    tokio::spawn({
        let token = token.clone();
        async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                token.cancel();
            }
        }
    });
    let mut run = tokio::spawn(agent::run(shop.clone(), store.clone(), bus.clone(), None, spec, token));

    let mut err = std::io::stderr();
    let mut out = std::io::stdout();
    let mut show = |event: &Event| match event {
        Event::ReasoningDelta { text, .. } => {
            let _ = err.write_all(dim(&safe(text)).as_bytes());
        }
        Event::TextDelta { text, .. } => {
            let _ = out.write_all(safe(text).as_bytes());
            let _ = out.flush();
        }
        Event::ToolResult { ok, summary, .. } => {
            let _ = out.write_all(format!("{} {summary}\n", dim(if *ok { "  ok" } else { " ERR" })).as_bytes());
        }
        Event::AgentStopped { reason, .. } => {
            let _ = err.write_all(dim(&format!("\n[{}]\n", reason)).as_bytes());
        }
        Event::SignOff { title, detail, .. } => {
            let _ = out.write_all(dim(&format!("NEEDS YOU  {title}\n  {detail}\n")).as_bytes());
        }
        _ => {}
    };
    let summary = loop {
        tokio::select! {
            event = rx.recv() => if let Ok(event) = event { show(&event); },
            done = &mut run => break done?,
        }
    };
    while let Ok(event) = rx.try_recv() {
        show(&event);
    }
    let _ = out.flush();
    println!();
    println!(
        "{}",
        dim(&format!(
            "turns {}, tokens in {} (cached {}) out {}, cost {}, shift {}",
            summary.turns,
            summary.usage.input,
            summary.usage.cached,
            summary.usage.output,
            summary.charge,
            store.id
        ))
    );
    Ok(())
}

/// Read a saved order. It is what `sweatshop plan` wrote, a plan with its card.
fn read_order(file: &std::path::Path) -> anyhow::Result<Proposal> {
    let value: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(file)?).with_context(|| format!("reading {}", file.display()))?;
    serde_json::from_value(value).context("the file is not a work order the Shop wrote. Write one with sweatshop plan")
}

/// Check an order against everything that can be checked without a model, and
/// say what is wrong with it.
fn check(order: &workorder::WorkOrder, shop: &AppCtx) -> anyhow::Result<()> {
    let report = workorder::validate(order, &shop.router.known(), &kim::payroll(&shop.staff));
    for problem in report.problems.iter().chain(&report.warnings) {
        let unit = problem.unit.as_deref().map(|unit| format!("{unit}: ")).unwrap_or_default();
        println!("{} {unit}{}", if report.problems.contains(problem) { "problem" } else { "warning" }, problem.text);
    }
    if !report.is_clear() {
        anyhow::bail!("{} problems. Nothing runs until they are fixed", report.problems.len());
    }
    Ok(())
}

/// Take a brief through the clarity gate and write a priced work order. Kim
/// reads, asks on stdin with his default beside each question, writes, and the
/// harness validates and prices. Nothing is spent on the work itself.
async fn headless_plan(ctx: AppCtx, brief: Vec<String>, yes: bool, validate: Option<PathBuf>) -> anyhow::Result<()> {
    let shop = Arc::new(ctx);
    if let Some(file) = validate {
        let proposal = read_order(&file)?;
        return check(&proposal.plan.order, &shop);
    }
    let text = brief.join(" ");
    if text.trim().is_empty() {
        anyhow::bail!("plan needs a brief");
    }
    let store = Arc::new(shift::ShiftStore::create(&shop.paths.data_dir, &shop.cwd)?);
    store.set_title(&text.chars().take(80).collect::<String>())?;
    let bus = Bus::new();
    tokio::spawn(agent::record(store.clone(), shop.secrets.clone(), bus.subscribe()));
    tokio::spawn({
        let mut notices = bus.subscribe();
        async move {
            while let Ok(event) = notices.recv().await {
                if let Event::Notice { text } = event.as_ref() {
                    eprintln!("{text}");
                }
            }
        }
    });
    let token = CancellationToken::new();
    let mut intake = kim::read(&shop, &store, &bus, &text, None, 0, token.clone()).await.map_err(anyhow::Error::msg)?;
    if kim::gate(&intake, 0) == kim::Gate::Small {
        println!("Kim calls this a small ask, with no plan to write. Send it straight.");
        println!("  sweatshop run \"{text}\"");
        return Ok(());
    }
    if kim::gate(&intake, 0) == kim::Gate::Ask {
        println!("Kim asks. Enter takes his default.");
        let mut reply = String::new();
        for question in intake.open() {
            println!("  {}  {}\n      default  {}", question.id, question.ask, question.default);
            if !yes {
                print!("{}: ", question.id);
                std::io::stdout().flush()?;
                let mut line = String::new();
                std::io::stdin().read_line(&mut line)?;
                reply.push_str(&format!("{}: {}\n", question.id, line.trim()));
            }
        }
        // A blank answer is the default, and so is a question left out of the template.
        intake = kim::parse_reply(&reply, &intake).unwrap_or_else(|| intake.clone());
        for question in &mut intake.open_questions {
            if question.answer.is_none() {
                question.answer = Some(question.default.clone());
            }
        }
        bus.publish(Event::Intake { json: serde_json::to_value(&intake)? });
    }
    let order = kim::write(&shop, &store, &bus, None, &text, &intake, token).await.map_err(anyhow::Error::msg)?;
    check(&order, &shop)?;
    let at = chrono::Utc::now();
    let (spent, blocked, results) = (shop.ledger.window(at - chrono::Duration::hours(5)), router::blocked(&shop).await, shop.results.all());
    let proposal = kim::propose(&text, intake, order, &kim::Market { catalog: &shop.catalog, rules: &shop.router, results: &results, ledger: &shop.ledger, spent: &spent, blocked: &blocked, at }, shop.cfg.agent.max_turns, shop.cfg.agent.overrun_ratio).map_err(anyhow::Error::msg)?;
    let path = store.dir.join("order.json");
    store.save_json("order.json", &serde_json::to_value(&proposal)?)?;
    println!("{}\n", proposal.plan.order.goal);
    println!("estimate {:.3} credits, night shift {:.3}, ceiling {} credits, {} turns, {} minutes", proposal.card.credits, proposal.card.night_credits, proposal.plan.order.ceiling.credits, proposal.plan.order.ceiling.turns, proposal.plan.order.ceiling.minutes);
    for windows in &proposal.card.windows {
        println!("  {}  {:.1}% of the 5 hour window, {:.1}% of the week", windows.provider, windows.five_hour.percent(proposal.card.credits), windows.weekly.as_ref().map_or(0.0, |week| week.percent(proposal.card.credits)));
    }
    for unit in &proposal.plan.order.units {
        let work = proposal.lines.iter().find(|line| line.unit == unit.id && line.stage == workorder::Stage::Work);
        println!("  {:<14} {:<10} {:<16} {:<5} {:>8.3} credits  {}", unit.id, unit.kind, work.map_or(String::new(), |line| line.pick.model.clone()), work.map_or(String::new(), |line| line.pick.effort.clone()), proposal.plan.estimate(&unit.id, &proposal.lines).credits, unit.check.text());
    }
    for problem in &workorder::validate(&proposal.plan.order, &shop.router.known(), &kim::payroll(&shop.staff)).warnings {
        println!("  judgment check  {}", problem.text);
    }
    println!("\nsaved to {}", path.display());
    println!("run it with   sweatshop order {}", path.display());
    Ok(())
}

/// Run a saved order through the swarm. Nobody can answer a gate, so nothing
/// asks. Each unit that passes its check and its lead comes back on its own.
async fn headless_order(ctx: AppCtx, file: PathBuf) -> anyhow::Result<()> {
    let mut proposal = read_order(&file)?;
    let shop = Arc::new(ctx);
    check(&proposal.plan.order, &shop)?;
    proposal.plan.status = Status::Approved;
    let store = Arc::new(shift::ShiftStore::create(&shop.paths.data_dir, &shop.cwd)?);
    store.set_title(&proposal.plan.order.goal.chars().take(80).collect::<String>())?;
    let bus = Bus::new();
    tokio::spawn(agent::record(store.clone(), shop.secrets.clone(), bus.subscribe()));
    let handle = swarm::start(shop.clone(), store.clone(), bus.clone(), proposal.plan, proposal.lines, CancellationToken::new()).await.map_err(anyhow::Error::msg)?;
    tokio::spawn({
        let token = handle.token.clone();
        async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                token.cancel();
            }
        }
    });
    let mut done = handle.done;
    let mut rx = bus.subscribe();
    let mut said_stopped = std::collections::HashSet::new();
    let joined = loop {
        tokio::select! {
            // Read once. A handle polled again after it finished panics.
            joined = &mut done => break joined,
            event = rx.recv() => match event {
                Ok(event) => match event.as_ref() {
                    Event::Notice { text } => println!("{text}"),
                    Event::AgentStopped { agent, reason } if reason != "done" && said_stopped.insert(agent.0.clone()) => println!("  {} stopped. {reason}", agent),
                    // Nobody is at a desk to press m, so each verified unit comes back on its own.
                    Event::WorkOrder { json } => {
                        if let Ok(plan) = serde_json::from_value::<Plan>(json.clone()) {
                            for index in plan.mergeable() {
                                let _ = handle.commands.send(swarm::Command::Merge(index));
                            }
                        }
                    }
                    _ => {}
                },
                // Behind or closed changes nothing. The order still ends on its own.
                Err(_) => {}
            },
        }
    };
    while let Ok(event) = rx.try_recv() {
        if let Event::Notice { text } = event.as_ref() {
            println!("{text}");
        }
    }
    let plan = joined?;
    println!("\n{}", plan.report.as_deref().unwrap_or_default());
    let failed = plan.progress.iter().filter(|progress| matches!(progress.state, workorder::State::Failed | workorder::State::Stopped | workorder::State::Skipped)).count();
    println!("shift {}. Spent {} of an estimated {}.", store.id, plan.spent(), plan.estimated);
    if failed > 0 {
        anyhow::bail!("{failed} of {} units did not finish", plan.order.units.len());
    }
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let cwd = std::env::current_dir()?;
    let ctx = AppCtx::load(cwd)?;
    let _guard = init_logging(&ctx.paths.log_dir());
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let outcome = runtime.block_on(async move {
        match cli.cmd.unwrap_or(Cmd::Desk) {
            Cmd::Desk => sweatshop_tui::app::run(ctx, sweatshop_tui::app::Options { shift: cli.shift }).await?,
            Cmd::Models { cmd: ModelsCmd::Ping } => {
                let ids: Vec<String> = ctx.catalog.models.iter().map(|m| m.id.clone()).collect();
                let mut reports = Vec::new();
                for id in &ids {
                    reports.push(ping::ping_model(&ctx, id).await);
                }
                reports.push(ping::ping_jev(&ctx).await);
                ping::print(&reports);
            }
            Cmd::Models { cmd: ModelsCmd::List } => {
                for m in &ctx.catalog.models {
                    let effort = m.efforts.join("/");
                    let meters = m
                        .meters
                        .map(|x| format!("in {} cached {} out {}", x.input, x.cached, x.output))
                        .or(m.prices.map(|p| format!("$in {} cached {} out {}", p.input, p.cached, p.output)))
                        .unwrap_or_else(|| "free".into());
                    println!("{:<18} {:<6} {:<14} ctx {:>9}  {}", m.id, m.provider, effort, m.context, meters);
                }
            }
            Cmd::Run { prompt, model, effort, agent, persona, max_turns, private } => {
                let model = model.unwrap_or_else(|| "glm-5.4".into());
                let effort = effort.unwrap_or_else(|| "high".into());
                headless_run(ctx, prompt, model, effort, agent, persona, max_turns, private).await?
            }
            Cmd::Undo { shift, last } => {
                let store = shift::ShiftStore::open(&ctx.paths.data_dir, &shift)?;
                for line in store.undo_last(last)? {
                    println!("{line}");
                }
            }
            Cmd::Shifts => {
                for meta in shift::ShiftStore::list(&ctx.paths.data_dir) {
                    println!("{}  {}  {}", meta.id, meta.created, meta.title);
                }
            }
            Cmd::Plan { brief, yes, validate } => headless_plan(ctx, brief, yes, validate).await?,
            Cmd::Order { file } => headless_order(ctx, file).await?,
            Cmd::Keys => {
                let keymap = sweatshop_tui::keymap::Keymap::load(&ctx.paths)?;
                print!("{}", sweatshop_tui::keymap::cheatsheet(&keymap));
            }
        }
        anyhow::Ok(())
    });
    // The recorder finishes writing the shift before the process goes.
    runtime.shutdown_timeout(std::time::Duration::from_secs(3));
    outcome
}

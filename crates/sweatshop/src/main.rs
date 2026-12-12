use std::io::{IsTerminal, Write};
use std::sync::Arc;

use clap::{Parser, Subcommand};
use sweatshop_core::ctx::AppCtx;
use sweatshop_core::event::Event;
use sweatshop_core::{agent, ping, shift, Bus};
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

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let cwd = std::env::current_dir()?;
    let ctx = AppCtx::load(cwd)?;
    let _guard = init_logging(&ctx.paths.log_dir());
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    runtime.block_on(async move {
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
            Cmd::Keys => {
                let keymap = sweatshop_tui::keymap::Keymap::load(&ctx.paths)?;
                print!("{}", sweatshop_tui::keymap::cheatsheet(&keymap));
            }
        }
        anyhow::Ok(())
    })
}

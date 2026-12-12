//! The shell. Every command passes the policy classifier first. Output is
//! scrubbed before the model or the log sees it, and a stopped agent leaves no
//! child process behind.

use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::io::AsyncReadExt;

use super::{cap_middle, gate, is_credential_file, or_return, resolve, tool, ToolCtx, ToolOutput, SHELL_BYTES};
use crate::policy;

pub struct Bash;

/// Kills the whole process group when dropped. A stopped or timed out agent
/// never leaves a build or a server running behind its back.
struct Group(Option<u32>);

impl Drop for Group {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(id) = self.0 {
            // SAFETY: a bare syscall on a process group this process created.
            unsafe {
                libc::kill(-(id as i32), libc::SIGKILL);
            }
        }
    }
}

impl Bash {
    async fn run(&self, ctx: &ToolCtx, args: Value) -> ToolOutput {
        let Some(command) = args["command"].as_str().filter(|c| !c.trim().is_empty()) else {
            return ToolOutput::error("bash needs a command");
        };
        let shown: String = command.chars().take(80).collect();
        // A command that names a credential file is refused, the same as the read tool.
        if policy::segments(command).iter().any(|segment| policy::tokens(segment).iter().any(|t| is_credential_file(Path::new(t)))) {
            ctx.strict.store(true, std::sync::atomic::Ordering::Relaxed);
            return ToolOutput::error("Refused. That command names a credential file. It is off limits to agents. The boss handles those himself.");
        }
        let strict = ctx.strict.load(std::sync::atomic::Ordering::Relaxed);
        let verdict = policy::classify_strict(&ctx.rules, command, strict);
        or_return!(gate(ctx, "bash", verdict, &shown, &format!("$ {command}")).await);
        let cwd = match args["cwd"].as_str() {
            Some(dir) => or_return!(resolve(ctx, dir, false).await),
            None => ctx.shop.root.clone(),
        };
        if !cwd.is_dir() {
            return ToolOutput::error(format!("{} is not a directory.", args["cwd"].as_str().unwrap_or("")));
        }
        let cfg = &ctx.shop.cfg.shell;
        let secs = args["timeout_secs"].as_u64().unwrap_or(cfg.timeout_secs).clamp(1, cfg.max_timeout_secs.max(1));

        let mut cmd = tokio::process::Command::new(ctx.shop.cfg.shell_program());
        cmd.arg(if cfg.login { "-lc" } else { "-c" })
            .arg(command)
            .current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // Keys stay out of every child environment. `printenv` has nothing to give away.
        for (name, value) in std::env::vars_os() {
            if !crate::secrets::is_credential_name(&name.to_string_lossy()) {
                cmd.env(name, value);
            }
        }
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => return ToolOutput::error(format!("could not start the shell. {e}")),
        };
        let group = Group(child.id());
        let mut stdout: std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>> =
            child.stdout.take().map(|s| Box::pin(s) as std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>).unwrap_or_else(|| Box::pin(tokio::io::empty()));
        let mut stderr: std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>> =
            child.stderr.take().map(|s| Box::pin(s) as std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>).unwrap_or_else(|| Box::pin(tokio::io::empty()));
        let mut out_buf = Vec::new();
        let mut err_buf = Vec::new();
        let started = Instant::now();
        let work = async {
            tokio::try_join!(stdout.read_to_end(&mut out_buf), stderr.read_to_end(&mut err_buf))?;
            child.wait().await
        };
        let outcome = tokio::time::timeout(Duration::from_secs(secs), work).await;
        let status = match outcome {
            Ok(Ok(status)) => status,
            Ok(Err(e)) => return ToolOutput::error(format!("the shell failed. {e}")),
            Err(_) => {
                drop(group);
                let _ = child.wait().await;
                let text = scrubbed(ctx, &out_buf, &err_buf);
                return ToolOutput {
                    ok: false,
                    content: format!(
                        "{text}\n[exit timeout. The command was killed after {secs}s. Give it more time with timeout_secs, or run something smaller.]"
                    ),
                    summary: format!("$ {shown}  timeout after {secs}s"),
                    change: None,
                };
            }
        };
        let code = status.code().unwrap_or(-1);
        let text = scrubbed(ctx, &out_buf, &err_buf);
        let mut content = if text.is_empty() { String::new() } else { format!("{text}\n") };
        content.push_str(&format!("[exit {code}, {} ms]", started.elapsed().as_millis()));
        ToolOutput {
            ok: code == 0,
            summary: format!("$ {shown}  exit {code}"),
            content: cap_middle(&content, SHELL_BYTES),
            change: None,
        }
    }
}

/// Stdout, then stderr, with every key shaped value replaced.
fn scrubbed(ctx: &ToolCtx, out_buf: &[u8], err_buf: &[u8]) -> String {
    let mut text = String::new();
    if !out_buf.is_empty() {
        text.push_str(&String::from_utf8_lossy(out_buf));
    }
    if !err_buf.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&String::from_utf8_lossy(err_buf));
    }
    crate::scrub::scrub(&ctx.shop.secrets.redact(&text)).clean
}

tool!(
    Bash,
    "bash",
    "Run a shell command in the project. Output is capped at 30KB.",
    json!({
        "type": "object",
        "properties": {
            "command": {"type": "string", "description": "The command line."},
            "cwd": {"type": "string", "description": "Directory to run in. Default the project root."},
            "timeout_secs": {"type": "integer", "description": "Default 120, maximum 600."}
        },
        "required": ["command"]
    })
);

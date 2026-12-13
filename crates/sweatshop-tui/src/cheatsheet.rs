//! The cheatsheet in its own window. Foot and kitty open one. A terminal named
//! in the environment gets one on a best effort. Anything else falls back to
//! the popup inside the Shop. [shelf: sweaty-shop/manual/views-and-hotkeys]

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result};
use sweatshop_core::config::{CheatsheetMode, Paths};

/// The mode that applies. `SWEATSHOP_CHEATSHEET` overrides the file, for a
/// scripted session over ssh.
pub fn effective(configured: CheatsheetMode) -> CheatsheetMode {
    match std::env::var("SWEATSHOP_CHEATSHEET").as_deref() {
        Ok("window") => CheatsheetMode::Window,
        Ok("popup") => CheatsheetMode::Popup,
        Ok("off") => CheatsheetMode::Off,
        _ => configured,
    }
}

/// What is on this machine for opening a window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launcher {
    Kitty,
    Foot,
    Terminal(String),
    None,
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// Whether a program can be run from here.
pub fn on_path(program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        let path = PathBuf::from(program);
        return is_executable(&path).then_some(path);
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths).map(|dir| dir.join(program)).find(|path| {
            // A bare name in the working directory is never a program.
            path.is_absolute() && is_executable(path)
        })
    })
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// Which window opener this session can use.
pub fn detect() -> Launcher {
    let term = var("TERM").unwrap_or_default();
    let in_kitty = var("KITTY_WINDOW_ID").is_some() || var("KITTY_LISTEN_ON").is_some() || term.starts_with("xterm-kitty");
    if in_kitty && on_path("kitty").is_some() {
        return Launcher::Kitty;
    }
    if term.starts_with("foot") && on_path("foot").is_some() {
        return Launcher::Foot;
    }
    var("TERMINAL").or_else(|| var("TERM_PROGRAM")).map_or(Launcher::None, Launcher::Terminal)
}

/// Launches so far. The second and later windows get their own number.
static OPENED: AtomicUsize = AtomicUsize::new(0);

/// Open the cheatsheet in a window of its own. False when nothing could open
/// one, and the caller shows the popup instead.
///
/// The window runs a pager over a file, so `q` closes it. It shares nothing
/// with the Shop. No pipe, no terminal, no process group.
pub fn open(text: &str, paths: &Paths, launcher: &Launcher) -> Result<bool> {
    let file = write(text, paths)?;
    let script = format!("less -R {} 2>/dev/null || cat {}", quote(&file), quote(&file));
    let title = "Sweaty Shop hotkeys";
    let mut command = match launcher {
        Launcher::Kitty => {
            let mut command = Command::new("kitty");
            command.args(["--class", "sweatshop.hotkeys", "--title", title, "sh", "-c"]);
            command
        }
        Launcher::Foot => {
            let mut command = Command::new("foot");
            command.args(["--app-id=sweatshop.hotkeys", "--title", title, "sh", "-c"]);
            command
        }
        // Most terminals take `-e`. The ones that do not simply fail to open.
        Launcher::Terminal(name) => {
            let mut command = Command::new(name);
            command.args(["-e", "sh", "-c"]);
            command
        }
        Launcher::None => return Ok(false),
    };
    command
        .arg(script)
        .env("SWEATSHOP_HOTKEYS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .current_dir(paths.cache_dir.clone());
    // Its own process group, so a Ctrl+C in the Shop never reaches it.
    command.process_group(0);
    let mut child = command.spawn().with_context(|| format!("opening a window with {}", launcher_name(launcher)))?;
    OPENED.fetch_add(1, Ordering::Relaxed);
    // Reaped in the background. The Shop never waits on it.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(true)
}

fn launcher_name(launcher: &Launcher) -> String {
    match launcher {
        Launcher::Kitty => "kitty".into(),
        Launcher::Foot => "foot".into(),
        Launcher::Terminal(name) => name.clone(),
        Launcher::None => "nothing".into(),
    }
}

/// A path made safe for a shell word.
fn quote(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
}

/// The sheet goes in the cache dir, overwritten every time, so it is whatever
/// the keymap says now.
fn write(text: &str, paths: &Paths) -> Result<PathBuf> {
    std::fs::create_dir_all(&paths.cache_dir).with_context(|| format!("creating {}", paths.cache_dir.display()))?;
    let file = paths.cache_dir.join("hotkeys.txt");
    std::fs::write(&file, text).with_context(|| format!("writing {}", file.display()))?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_overrides_the_file() {
        assert_eq!(effective(CheatsheetMode::Window), CheatsheetMode::Window);
    }

    #[test]
    fn a_program_is_found_on_the_path_and_never_in_the_working_directory() {
        assert!(on_path("sh").is_some(), "every machine has a shell");
        assert!(on_path("sweatshop-no-such-program-xyz").is_none());
        assert!(on_path("./sh").is_none(), "a relative path is not looked up");
    }

    #[test]
    fn a_path_with_a_quote_is_still_one_word() {
        assert_eq!(quote(Path::new("/tmp/it's here.txt")), "'/tmp/it'\\''s here.txt'");
    }
}

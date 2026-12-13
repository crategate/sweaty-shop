//! The terminal guard. Everything the Shop turns on is turned off again on
//! every way out, a panic included. [shelf: sweaty-shop/manual/views-and-hotkeys]

use std::io::{stdout, IsTerminal, Write};

use anyhow::{Context, Result, bail};
use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    DisableBracketedPaste, EnableBracketedPaste, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};

/// What the Shop turned on. Turning it off is one call, safe to repeat.
pub struct Guard {
    armed: bool,
}

impl Guard {
    /// Raw mode, the alternate screen, bracketed paste, and unambiguous keys.
    /// The mouse is never captured.
    pub fn enter() -> Result<Guard> {
        if !stdout().is_terminal() {
            bail!("stdout is not a terminal. The Shop needs one to draw in. For a script, use `sweatshop run`.");
        }
        enable_raw_mode().context("raw mode was refused")?;
        let mut out = stdout();
        let on = execute!(
            out,
            EnterAlternateScreen,
            EnableBracketedPaste,
            // Esc arrives at once instead of after a wait, and C-i is not Tab.
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES),
            Hide
        );
        let flushed = out.flush();
        if let Err(e) = on.and(flushed) {
            restore();
            return Err(e).context("the terminal refused the screen modes");
        }
        // A panic unwinds through Drop, and the message prints after. The hook
        // puts the terminal back first, so the message lands on the real screen.
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            before(info);
        }));
        Ok(Guard { armed: true })
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if self.armed {
            restore();
        }
    }
}

/// Put the terminal back. Idempotent, and never panics.
pub fn restore() {
    let _ = execute!(stdout(), PopKeyboardEnhancementFlags, DisableBracketedPaste, Show);
    let _ = execute!(stdout(), LeaveAlternateScreen);
    // Raw mode off last, so nothing typed on the way out is swallowed.
    let _ = disable_raw_mode();
    let _ = stdout().flush();
}

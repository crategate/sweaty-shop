//! Keys and chords. One physical press is one input. Releases never count.
//! [shelf: sweaty-shop/manual/views-and-hotkeys]

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// Every key the Shop knows. `Ctrl` is its own variant so `C-h` is not `h`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Enter,
    Esc,
    Tab,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PgUp,
    PgDn,
    Up,
    Down,
    Left,
    Right,
}

/// What the one input owner hands the model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Key(Key),
    /// A bracketed paste. Its newlines are text.
    Paste(String),
    /// The animation clock. It changes timing, never content.
    Tick(std::time::Instant),
}

impl Key {
    /// From a terminal event. None for releases and for chords nobody mapped.
    pub fn from_event(event: KeyEvent) -> Option<Input> {
        if !matches!(event.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            return None;
        }
        let unused = event.modifiers.intersects(KeyModifiers::ALT | KeyModifiers::SUPER | KeyModifiers::HYPER | KeyModifiers::META);
        if unused {
            return None;
        }
        let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);
        let key = match event.code {
            // A terminal may report Ctrl+I as Tab and Ctrl+M as Enter. Either way it is one key.
            KeyCode::Tab | KeyCode::BackTab => Key::Tab,
            KeyCode::Enter => Key::Enter,
            KeyCode::Esc => Key::Esc,
            KeyCode::Backspace => Key::Backspace,
            KeyCode::Delete => Key::Delete,
            KeyCode::Insert => Key::Insert,
            KeyCode::Home => Key::Home,
            KeyCode::End => Key::End,
            KeyCode::PageUp => Key::PgUp,
            KeyCode::PageDown => Key::PgDn,
            KeyCode::Up => Key::Up,
            KeyCode::Down => Key::Down,
            KeyCode::Left => Key::Left,
            KeyCode::Right => Key::Right,
            KeyCode::Char(c) if ctrl => Key::Ctrl(c.to_ascii_lowercase()),
            KeyCode::Char(c) => Key::Char(c),
            _ => return None,
        };
        Some(Input::Key(key))
    }

    /// The notation of the keymap file. `C-h`, `<Space>`, `{`, `g`.
    pub fn parse(word: &str) -> Option<Key> {
        if let Some(inner) = word.strip_prefix('<').and_then(|w| w.strip_suffix('>')) {
            return match inner {
                "Space" => Some(Key::Char(' ')),
                "Enter" => Some(Key::Enter),
                "Esc" => Some(Key::Esc),
                "Tab" => Some(Key::Tab),
                "Bs" => Some(Key::Backspace),
                "Del" => Some(Key::Delete),
                "Ins" => Some(Key::Insert),
                "Home" => Some(Key::Home),
                "End" => Some(Key::End),
                "PgUp" => Some(Key::PgUp),
                "PgDn" => Some(Key::PgDn),
                "Up" => Some(Key::Up),
                "Down" => Some(Key::Down),
                "Left" => Some(Key::Left),
                "Right" => Some(Key::Right),
                _ => None,
            };
        }
        if let Some(rest) = word.strip_prefix("C-") {
            let mut chars = rest.chars();
            return match (chars.next(), chars.next()) {
                (Some(c), None) => Some(Key::Ctrl(c.to_ascii_lowercase())),
                _ => None,
            };
        }
        let mut chars = word.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => Some(Key::Char(c)),
            _ => None,
        }
    }

    /// A chord from the keymap file. `"<Space> c"` is two keys.
    pub fn parse_chord(notation: &str) -> Option<Vec<Key>> {
        let keys: Vec<Key> = notation.split_whitespace().map(Key::parse).collect::<Option<_>>()?;
        (!keys.is_empty()).then_some(keys)
    }

    /// How a hint shows it.
    pub fn show(self) -> String {
        match self {
            Key::Char(' ') => "<Space>".into(),
            Key::Char(c) => c.to_string(),
            Key::Ctrl(c) => format!("C-{c}"),
            Key::Enter => "<Enter>".into(),
            Key::Esc => "<Esc>".into(),
            Key::Tab => "<Tab>".into(),
            Key::Backspace => "<Bs>".into(),
            Key::Delete => "<Del>".into(),
            Key::Insert => "<Ins>".into(),
            Key::Home => "<Home>".into(),
            Key::End => "<End>".into(),
            Key::PgUp => "<PgUp>".into(),
            Key::PgDn => "<PgDn>".into(),
            Key::Up => "<Up>".into(),
            Key::Down => "<Down>".into(),
            Key::Left => "<Left>".into(),
            Key::Right => "<Right>".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: KeyCode, modifiers: KeyModifiers) -> Option<Input> {
        Key::from_event(KeyEvent::new(code, modifiers))
    }

    #[test]
    fn a_release_is_not_a_press() {
        let mut release = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
        release.kind = KeyEventKind::Release;
        assert!(Key::from_event(release).is_none());
    }

    #[test]
    fn control_keys_are_their_own_keys_and_tab_is_tab() {
        assert_eq!(press(KeyCode::Tab, KeyModifiers::CONTROL), Some(Input::Key(Key::Tab)));
        assert_eq!(press(KeyCode::Enter, KeyModifiers::CONTROL), Some(Input::Key(Key::Enter)));
        assert_eq!(press(KeyCode::Char('h'), KeyModifiers::CONTROL), Some(Input::Key(Key::Ctrl('h'))));
        assert_eq!(press(KeyCode::Char('H'), KeyModifiers::SHIFT), Some(Input::Key(Key::Char('H'))));
        assert_eq!(press(KeyCode::Char(' '), KeyModifiers::NONE), Some(Input::Key(Key::Char(' '))));
        assert!(press(KeyCode::Char('x'), KeyModifiers::ALT).is_none(), "alt chords are nobody's");
    }

    #[test]
    fn notation_round_trips() {
        assert_eq!(Key::parse_chord("<Space> c"), Some(vec![Key::Char(' '), Key::Char('c')]));
        assert_eq!(Key::parse_chord("g g"), Some(vec![Key::Char('g'), Key::Char('g')]));
        assert_eq!(Key::parse_chord("C-h"), Some(vec![Key::Ctrl('h')]));
        assert_eq!(Key::parse_chord("{"), Some(vec![Key::Char('{')]));
        assert_eq!(Key::parse_chord("<PgDn>"), Some(vec![Key::PgDn]));
        assert!(Key::parse_chord("<Nope>").is_none());
        assert!(Key::parse_chord("ab").is_none());
        assert_eq!(Key::Char(' ').show(), "<Space>");
        assert_eq!(Key::Ctrl('h').show(), "C-h");
    }
}

//! The keymap. Data, not code. The cheatsheet is generated from it, so the two
//! cannot drift. [shelf: sweaty-shop/manual/views-and-hotkeys]

use std::collections::HashMap;

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use sweatshop_core::config::Paths;

use crate::keys::Key;

pub const DEFAULT_KEYMAP: &str = include_str!("../../../config/keymap.toml");

/// Where a key is pressed. Each place has its own bindings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Normal,
    Insert,
    Catwalk,
    Micromanage,
    Tray,
    Workorder,
    Clarity,
}

const SECTIONS: &[Section] = &[Section::Normal, Section::Insert, Section::Catwalk, Section::Micromanage, Section::Tray, Section::Workorder, Section::Clarity];

impl Section {
    pub fn title(self) -> &'static str {
        match self {
            Section::Normal => "NORMAL, on the Desk",
            Section::Insert => "INSERT, the composer",
            Section::Catwalk => "CATWALK",
            Section::Micromanage => "MICROMANAGE",
            Section::Tray => "TRAY, sign-offs waiting",
            Section::Workorder => "WORK ORDER",
            Section::Clarity => "CLARITY, questions from Chuma",
        }
    }
}

/// Everything a key can do. A binding that names anything else fails to load.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    Left,
    Down,
    Up,
    Right,
    HalfDown,
    HalfUp,
    Top,
    Bottom,
    JumpPrev,
    JumpNext,
    FocusLeft,
    FocusRight,
    FocusDown,
    FocusUp,
    Insert,
    Append,
    OpenLine,
    Send,
    Undo,
    Catwalk,
    ToggleFloor,
    StopAgent,
    WorkOrder,
    Plan,
    Clarity,
    WorkerQuestions,
    Settings,
    MergeUnit,
    ResumeSwarm,
    ToggleReport,
    AcceptDefaults,
    Reply,
    Search,
    SearchNext,
    SearchPrev,
    Command,
    PickAgent,
    PickModel,
    PickShift,
    Tray,
    Cheatsheet,
    YankMessage,
    Quit,
    Clear,
    OpenAgent,
    StopSwarm,
    Freeze,
    Live,
    Back,
    PrevAgent,
    NextAgent,
    ToggleFullDiff,
    PauseAgent,
    ResumeAgent,
    TypeToAgent,
    Approve,
    Deny,
    ApproveAll,
    Close,
    ToggleUnit,
    Reject,
    ToNormal,
    Newline,
    Indent,
    Backspace,
    Delete,
    DeleteWord,
    DraftUndo,
    DraftRedo,
    LineStart,
    LineEnd,
}

impl Action {
    pub fn parse(name: &str) -> Option<Action> {
        use Action::*;
        Some(match name {
            "Left" => Left,
            "Down" => Down,
            "Up" => Up,
            "Right" => Right,
            "HalfDown" => HalfDown,
            "HalfUp" => HalfUp,
            "Top" => Top,
            "Bottom" => Bottom,
            "JumpPrev" => JumpPrev,
            "JumpNext" => JumpNext,
            "FocusLeft" => FocusLeft,
            "FocusRight" => FocusRight,
            "FocusDown" => FocusDown,
            "FocusUp" => FocusUp,
            "Insert" => Insert,
            "Append" => Append,
            "OpenLine" => OpenLine,
            "Send" => Send,
            "Undo" => Undo,
            "Catwalk" => Catwalk,
            "ToggleFloor" => ToggleFloor,
            "StopAgent" => StopAgent,
            "WorkOrder" => WorkOrder,
            "Search" => Search,
            "SearchNext" => SearchNext,
            "SearchPrev" => SearchPrev,
            "Command" => Command,
            "PickAgent" => PickAgent,
            "PickModel" => PickModel,
            "PickShift" => PickShift,
            "Tray" => Tray,
            "Cheatsheet" => Cheatsheet,
            "YankMessage" => YankMessage,
            "Quit" => Quit,
            "Clear" => Clear,
            "OpenAgent" => OpenAgent,
            "StopSwarm" => StopSwarm,
            "Freeze" => Freeze,
            "Live" => Live,
            "Back" => Back,
            "PrevAgent" => PrevAgent,
            "NextAgent" => NextAgent,
            "ToggleFullDiff" => ToggleFullDiff,
            "PauseAgent" => PauseAgent,
            "ResumeAgent" => ResumeAgent,
            "TypeToAgent" => TypeToAgent,
            "Approve" => Approve,
            "Deny" => Deny,
            "ApproveAll" => ApproveAll,
            "Close" => Close,
            "ToggleUnit" => ToggleUnit,
            "Reject" => Reject,
            "Plan" => Plan,
            "Clarity" => Clarity,
            "WorkerQuestions" => WorkerQuestions,
            "Settings" => Settings,
            "MergeUnit" => MergeUnit,
            "ResumeSwarm" => ResumeSwarm,
            "ToggleReport" => ToggleReport,
            "AcceptDefaults" => AcceptDefaults,
            "Reply" => Reply,
            "ToNormal" => ToNormal,
            "Newline" => Newline,
            "Indent" => Indent,
            "Backspace" => Backspace,
            "Delete" => Delete,
            "DeleteWord" => DeleteWord,
            "DraftUndo" => DraftUndo,
            "DraftRedo" => DraftRedo,
            "LineStart" => LineStart,
            "LineEnd" => LineEnd,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Binding {
    pub keys: String,
    pub action: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub group: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct KeymapFile {
    enter_sends: bool,
    normal: Vec<Binding>,
    insert: Vec<Binding>,
    catwalk: Vec<Binding>,
    micromanage: Vec<Binding>,
    tray: Vec<Binding>,
    workorder: Vec<Binding>,
    clarity: Vec<Binding>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chord {
    pub keys: Vec<Key>,
    pub notation: String,
    pub action: Action,
    pub desc: String,
    pub group: String,
}

#[derive(Clone, Debug, Default)]
pub struct Keymap {
    /// True when Enter sends from the composer instead of adding a newline.
    pub enter_sends: bool,
    sections: HashMap<Section, Vec<Chord>>,
}

/// What a pressed sequence means so far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Match {
    Hit(Chord),
    /// The start of a chord. Each next key with what it does.
    Pending(Vec<(String, String)>),
    Miss,
}

impl Keymap {
    pub fn load(paths: &Paths) -> Result<Keymap> {
        let base: KeymapFile = toml::from_str(DEFAULT_KEYMAP).context("the embedded keymap")?;
        let path = paths.config_dir.join("keymap.toml");
        let file = if path.exists() {
            let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
            // The flag is the user's the moment the file names it.
            let user: KeymapFile = toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
            KeymapFile { enter_sends: user.enter_sends || base.enter_sends, ..merge(base, user) }
        } else {
            base
        };
        let mut keymap = Keymap { enter_sends: file.enter_sends, sections: HashMap::new() };
        for (section, bindings) in [
            (Section::Normal, &file.normal),
            (Section::Insert, &file.insert),
            (Section::Catwalk, &file.catwalk),
            (Section::Micromanage, &file.micromanage),
            (Section::Tray, &file.tray),
            (Section::Workorder, &file.workorder),
            (Section::Clarity, &file.clarity),
        ] {
            let mut chords = Vec::new();
            for binding in bindings {
                let Some(keys) = Key::parse_chord(&binding.keys) else {
                    bail!("{} binding {:?} is not a key the Shop knows", section.title(), binding.keys);
                };
                let Some(action) = Action::parse(&binding.action) else {
                    bail!("{} binding {:?} names {}, which is not an action", section.title(), binding.keys, binding.action);
                };
                if chords.iter().any(|c: &Chord| c.notation == binding.keys) {
                    bail!("{} binds {:?} twice", section.title(), binding.keys);
                }
                let (action, desc) = match (section, action) {
                    (Section::Insert, Action::Newline) if keymap.enter_sends => (Action::Send, "send the draft".into()),
                    _ => (action, binding.desc.clone()),
                };
                chords.push(Chord { keys, notation: binding.keys.clone(), action, desc, group: binding.group.clone() });
            }
            // A shorter chord would fire first and the longer one could never be reached.
            for (i, a) in chords.iter().enumerate() {
                for (j, b) in chords.iter().enumerate() {
                    if i != j && b.keys.starts_with(&a.keys) {
                        bail!("{}: {:?} shadows {:?}, the longer one could never fire", section.title(), a.notation, b.notation);
                    }
                }
            }
            keymap.sections.insert(section, chords);
        }
        Ok(keymap)
    }

    pub fn section(&self, section: Section) -> &[Chord] {
        self.sections.get(&section).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Judge a pressed sequence. An exact match fires at once.
    pub fn match_chord(&self, section: Section, pressed: &[Key]) -> Match {
        let mut hints = Vec::new();
        for chord in self.section(section) {
            if !chord.keys.starts_with(pressed) {
                continue;
            }
            match chord.keys.get(pressed.len()) {
                None => return Match::Hit(chord.clone()),
                Some(next) => {
                    let shown = next.show();
                    if !hints.iter().any(|(key, _)| *key == shown) {
                        hints.push((shown, chord.desc.clone()));
                    }
                }
            }
        }
        if hints.is_empty() {
            Match::Miss
        } else {
            Match::Pending(hints)
        }
    }
}

/// A user binding with the same keys replaces the default. Any other is added.
fn merge(mut base: KeymapFile, user: KeymapFile) -> KeymapFile {
    fn one(base: &mut Vec<Binding>, user: Vec<Binding>) {
        for binding in user {
            match base.iter_mut().find(|b| b.keys == binding.keys) {
                Some(slot) => *slot = binding,
                None => base.push(binding),
            }
        }
    }
    one(&mut base.normal, user.normal);
    one(&mut base.insert, user.insert);
    one(&mut base.catwalk, user.catwalk);
    one(&mut base.micromanage, user.micromanage);
    one(&mut base.tray, user.tray);
    one(&mut base.workorder, user.workorder);
    one(&mut base.clarity, user.clarity);
    base
}

/// The cheatsheet, straight from the bindings. Grouped, with the keys in a column.
pub fn cheatsheet(keymap: &Keymap) -> String {
    let mut out = String::from("Sweaty Shop hotkeys\n\n");
    for section in SECTIONS {
        let chords = keymap.section(*section);
        if chords.is_empty() {
            continue;
        }
        out.push_str(section.title());
        out.push('\n');
        let width = chords.iter().map(|c| c.notation.len()).max().unwrap_or(0);
        let mut groups: Vec<&str> = Vec::new();
        for chord in chords {
            if !groups.contains(&chord.group.as_str()) {
                groups.push(&chord.group);
            }
        }
        for group in groups {
            out.push_str(&format!("  {group}\n"));
            for chord in chords.iter().filter(|c| c.group == group) {
                out.push_str(&format!("    {:<width$}  {}\n", chord.notation, chord.desc));
            }
        }
        out.push('\n');
    }
    out.push_str("Send is Esc then Enter. A pasted newline never sends.\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keymap() -> Keymap {
        Keymap::load(&Paths::detect()).unwrap()
    }

    #[test]
    fn the_default_keymap_loads_and_chords_match() {
        let map = keymap();
        assert_eq!(map.section(Section::Normal).iter().filter(|c| c.keys.len() > 1).count(), 13, "g g, y y, and the eleven leader chords");
        assert!(matches!(map.match_chord(Section::Normal, &[Key::Char(' ')]), Match::Pending(hints) if hints.iter().any(|(k, _)| k == "c")));
        assert!(matches!(map.match_chord(Section::Normal, &[Key::Char(' '), Key::Char('c')]), Match::Hit(c) if c.action == Action::Catwalk));
        assert!(matches!(map.match_chord(Section::Normal, &[Key::Char('g')]), Match::Pending(_)));
        assert!(matches!(map.match_chord(Section::Normal, &[Key::Char('g'), Key::Char('g')]), Match::Hit(c) if c.action == Action::Top));
        assert!(matches!(map.match_chord(Section::Normal, &[Key::Ctrl('t')]), Match::Hit(c) if c.action == Action::ToggleFloor));
        assert_eq!(map.match_chord(Section::Normal, &[Key::Ctrl('z')]), Match::Miss);
    }

    #[test]
    fn a_user_binding_replaces_by_keys_and_adds_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("keymap.toml"),
            "[[normal]]\nkeys = \"q\"\naction = \"Clear\"\ndesc = \"clear instead of quit\"\n\n[[normal]]\nkeys = \"J\"\naction = \"Catwalk\"\ndesc = \"my own catwalk\"\n",
        )
        .unwrap();
        let paths = Paths { config_dir: dir.path().to_path_buf(), ..Paths::detect() };
        let map = Keymap::load(&paths).unwrap();
        let normal = map.section(Section::Normal);
        assert!(matches!(map.match_chord(Section::Normal, &[Key::Char('q')]), Match::Hit(c) if c.action == Action::Clear));
        assert!(matches!(map.match_chord(Section::Normal, &[Key::Char('J')]), Match::Hit(c) if c.action == Action::Catwalk));
        assert_eq!(normal.iter().filter(|c| c.notation == "q").count(), 1);
        assert!(normal.iter().any(|c| c.action == Action::Send), "the rest survive");
    }

    #[test]
    fn a_bad_binding_is_named_at_load() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().to_path_buf(), ..Paths::detect() };
        std::fs::write(dir.path().join("keymap.toml"), "[[normal]]\nkeys = \"z\"\naction = \"Frobnicate\"\ndesc = \"d\"\n").unwrap();
        let err = Keymap::load(&paths).unwrap_err().to_string();
        assert!(err.contains("Frobnicate"), "{err}");

        std::fs::write(dir.path().join("keymap.toml"), "[[normal]]\nkeys = \"y\"\naction = \"Clear\"\ndesc = \"d\"\n").unwrap();
        let err = Keymap::load(&paths).unwrap_err().to_string();
        assert!(err.contains("shadows"), "a chord that hides y y is refused. {err}");

        std::fs::write(dir.path().join("keymap.toml"), "[[normal]]\nkeys = \"<Bogus>\"\naction = \"Clear\"\ndesc = \"d\"\n").unwrap();
        assert!(Keymap::load(&paths).unwrap_err().to_string().contains("<Bogus>"));
    }

    #[test]
    fn enter_sends_when_the_file_says_so() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("keymap.toml"), "enter_sends = true\n").unwrap();
        let paths = Paths { config_dir: dir.path().to_path_buf(), ..Paths::detect() };
        let map = Keymap::load(&paths).unwrap();
        assert!(map.enter_sends);
        assert!(matches!(map.match_chord(Section::Insert, &[Key::Enter]), Match::Hit(c) if c.action == Action::Send));
        assert!(!keymap().enter_sends);
    }

    #[test]
    fn the_cheatsheet_comes_from_the_bindings() {
        let sheet = cheatsheet(&keymap());
        assert!(sheet.contains("NORMAL, on the Desk"));
        assert!(sheet.contains("<Space> c  catwalk, every agent live"));
        assert!(sheet.contains("INSERT, the composer"));
        assert!(!sheet.contains(" — "), "no em-dashes");
    }
}

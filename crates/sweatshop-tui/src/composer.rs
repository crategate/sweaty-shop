//! The composer. Multi-line text with a cursor, full undo, and a save on every
//! change. Nothing in here knows about events. Only a key moves it.
//! [shelf: sweaty-shop/manual/views-and-hotkeys]

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// How many earlier drafts undo can reach.
const UNDO_DEPTH: usize = 500;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Composer {
    pub text: String,
    /// A byte offset, always on a character boundary.
    pub cursor: usize,
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
    /// Set by every change. The runtime saves the draft and clears it.
    pub dirty: bool,
}

impl Composer {
    /// Replace the whole text without leaving an undo step. For a restore.
    pub fn set(&mut self, text: &str) {
        self.text = text.to_string();
        self.cursor = self.text.len();
        self.dirty = true;
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// The text before the cursor, on its own line.
    fn before(&self) -> &str {
        let start = self.text[..self.cursor].rfind('\n').map(|i| i + 1).unwrap_or(0);
        &self.text[start..self.cursor]
    }

    fn after(&self) -> &str {
        let end = self.text[self.cursor..].find('\n').map(|i| self.cursor + i).unwrap_or(self.text.len());
        &self.text[self.cursor..end]
    }

    /// The line the cursor is on, counted from the top.
    pub fn row(&self) -> usize {
        self.text[..self.cursor].matches('\n').count()
    }

    pub fn rows(&self) -> usize {
        self.text.matches('\n').count() + 1
    }

    fn remember(&mut self) {
        self.undo.push((self.text.clone(), self.cursor));
        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
    }

    /// Text goes in at the cursor. A paste keeps its newlines.
    pub fn insert(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.remember();
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
    }

    pub fn insert_char(&mut self, c: char) {
        let mut buf = [0u8; 4];
        self.insert(c.encode_utf8(&mut buf));
    }

    /// Delete back one grapheme. A combined character leaves as one.
    pub fn backspace(&mut self) {
        let Some((back, _)) = self.text[..self.cursor].grapheme_indices(true).next_back() else { return };
        self.remember();
        self.text.drain(back..self.cursor);
        self.cursor = back;
    }

    pub fn delete(&mut self) {
        let Some((_, grapheme)) = self.text[self.cursor..].grapheme_indices(true).next() else { return };
        let len = grapheme.len();
        self.remember();
        self.text.drain(self.cursor..self.cursor + len);
    }

    /// Delete back to the start of the word. Whitespace first, then the word.
    pub fn delete_word(&mut self) {
        let before = self.before();
        let trimmed = before.trim_end();
        let word_start = trimmed
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map(|(i, _)| i + 1)
            .unwrap_or(0);
        let line_start = self.cursor - before.len();
        let back = line_start + word_start;
        self.remember();
        self.text.drain(back..self.cursor);
        self.cursor = back;
    }

    pub fn left(&mut self) {
        if let Some((back, _)) = self.text[..self.cursor].grapheme_indices(true).next_back() {
            self.cursor = back;
        }
    }

    pub fn right(&mut self) {
        if let Some((len, _)) = self.text[self.cursor..].grapheme_indices(true).next() {
            self.cursor += len;
        }
    }

    pub fn line_start(&mut self) {
        self.cursor -= self.before().len();
        while self.cursor > 0 && self.text.as_bytes().get(self.cursor.wrapping_sub(1)) == Some(&b' ') {
            self.cursor -= 1;
        }
    }

    pub fn line_end(&mut self) {
        self.cursor += self.after().len();
    }

    /// Up or down a line, keeping the column where the text allows.
    pub fn vertical(&mut self, down: bool) {
        let column = self.before().width();
        let lines: Vec<&str> = self.text.split_inclusive('\n').collect();
        let row = self.row();
        let target = if down { Some(row + 1) } else { row.checked_sub(1) };
        let Some(target) = target.filter(|r| *r < lines.len()) else { return };
        let line = lines[target].trim_end_matches('\n');
        let mut width = 0;
        let mut offset = 0;
        for grapheme in line.graphemes(true) {
            if width >= column {
                break;
            }
            width += grapheme.width();
            offset += grapheme.len();
        }
        self.cursor = lines[..target].iter().map(|l| l.len()).sum::<usize>() + offset;
    }

    /// A newline that carries the indentation of the line above.
    pub fn newline(&mut self) {
        let indent: String = self.before().chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        self.insert_char('\n');
        self.insert(&indent);
    }

    pub fn indent(&mut self) {
        self.insert("    ");
    }

    /// Back one edit. The cursor goes back to where it was.
    pub fn undo(&mut self) {
        if let Some((text, cursor)) = self.undo.pop() {
            self.redo.push((std::mem::replace(&mut self.text, text), self.cursor));
            self.cursor = cursor.min(self.text.len());
            self.dirty = true;
        }
    }

    pub fn redo(&mut self) {
        if let Some((text, cursor)) = self.redo.pop() {
            self.undo.push((std::mem::replace(&mut self.text, text), self.cursor));
            self.cursor = cursor.min(self.text.len());
            self.dirty = true;
        }
    }

    /// Take the text for sending. The draft is empty after.
    pub fn take(&mut self) -> String {
        self.undo.clear();
        self.redo.clear();
        self.cursor = 0;
        self.dirty = true;
        std::mem::take(&mut self.text)
    }

    /// The draft for the file. The cursor rides on the last line.
    pub fn save(&self) -> String {
        format!("{}\u{4}{}", self.text, self.cursor)
    }

    /// The draft from the file. A file without a cursor mark puts it at the end.
    pub fn load(saved: &str) -> Composer {
        match saved.rsplit_once('\u{4}') {
            Some((text, cursor)) if cursor.parse::<usize>().is_ok_and(|c| c <= text.len() && text.is_char_boundary(c)) => {
                Composer { text: text.to_string(), cursor: cursor.parse().unwrap_or(0), ..Default::default() }
            }
            _ => Composer { cursor: saved.len(), text: saved.to_string(), ..Default::default() },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(text: &str) -> Composer {
        Composer { text: text.into(), cursor: text.len(), ..Default::default() }
    }

    #[test]
    fn typing_pastes_and_deletes_are_grapheme_safe() {
        let mut c = c("héllo");
        assert_eq!(c.cursor, 6, "a byte offset, not a character count");
        c.backspace();
        assert_eq!(c.text, "héll");
        c.insert(" 👍🏽");
        assert_eq!(c.text, "héll 👍🏽");
        c.backspace();
        assert_eq!(c.text, "héll ", "a skin tone modifier leaves with its hand");
        c.cursor = 0;
        c.delete();
        assert_eq!(c.text, "éll ");
        c.line_end();
        c.delete_word();
        assert_eq!(c.text, "", "the word and the space after it go");
    }

    #[test]
    fn a_paste_keeps_its_newlines_and_never_sends() {
        let mut c = c("a");
        c.insert("\nfirst\nsecond\n");
        assert_eq!(c.text, "a\nfirst\nsecond\n");
        assert_eq!(c.rows(), 4);
    }

    #[test]
    fn undo_reaches_every_earlier_draft_and_redo_comes_back() {
        let mut c = Composer::default();
        for ch in "abc".chars() {
            c.insert_char(ch);
        }
        c.backspace();
        assert_eq!(c.text, "ab");
        c.undo();
        assert_eq!(c.text, "abc");
        c.undo();
        c.undo();
        c.undo();
        assert_eq!(c.text, "", "back to the start");
        c.redo();
        assert_eq!(c.text, "a");
        c.insert_char('z');
        c.redo();
        assert_eq!(c.text, "az", "a new edit ends the redo branch");
    }

    #[test]
    fn the_cursor_moves_by_lines_and_keeps_its_column() {
        let mut c = c("one\ntwo\nthree");
        c.vertical(false);
        assert_eq!(&c.text[c.cursor..], "\nthree");
        c.vertical(false);
        assert_eq!(&c.text[c.cursor..], "\ntwo\nthree");
        c.vertical(false);
        assert_eq!(c.cursor, 3, "the top line keeps the column where it can");
        c.line_end();
        assert_eq!(&c.text[c.cursor..], "\ntwo\nthree");
        c.line_start();
        assert_eq!(c.cursor, 0);
        c.vertical(true);
        assert_eq!(&c.text[c.cursor..], "two\nthree", "a zero column stays a zero column");
    }

    #[test]
    fn a_newline_carries_the_indent() {
        let mut c = c("    fn main() {");
        c.newline();
        assert_eq!(c.text, "    fn main() {\n    ");
    }

    #[test]
    fn a_saved_draft_round_trips_with_its_cursor() {
        let mut c = c("half typed");
        c.cursor = 4;
        let back = Composer::load(&c.save());
        assert_eq!(back.text, "half typed");
        assert_eq!(back.cursor, 4);
        assert_eq!(Composer::load("no mark").cursor, 7);
    }

    #[test]
    fn taking_clears_the_undo_history() {
        let mut c = c("send me");
        c.take();
        c.undo();
        assert!(c.text.is_empty(), "a sent draft cannot come back by accident");
    }
}

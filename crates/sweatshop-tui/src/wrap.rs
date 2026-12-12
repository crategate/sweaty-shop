//! Wrapping styled text to a width. Every view uses this one wrapper, so the
//! line numbers a view counts are the lines it draws, and the cursor lands
//! where the text does.

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Wrapped lines. Each row knows the byte offset in the source where it starts.
#[derive(Clone, Debug, Default)]
pub struct Wrapped {
    pub lines: Vec<Line<'static>>,
    pub starts: Vec<usize>,
}

impl Wrapped {
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The row and column where a byte offset lands.
    pub fn position(&self, text: &str, at: usize, indent: usize) -> (usize, usize) {
        // Text that ends in a newline gets an empty last row, so the cursor
        // after it has a place to stand.
        let row = self.starts.partition_point(|start| *start <= at).saturating_sub(1);
        let start = self.starts.get(row).copied().unwrap_or(0);
        (row, indent + text.get(start..at).map(str::width).unwrap_or(0))
    }

    /// The text of a row, without its indent.
    pub fn row_text(&self, row: usize, indent: usize) -> String {
        self.lines.get(row).map(|line| line.to_string()).unwrap_or_default().chars().skip(indent).collect()
    }
}

/// Wrap plain text. A hard newline always breaks. A word longer than the width
/// breaks at the width.
pub fn wrap(text: &str, style: Style, width: usize, indent_first: &str, indent_rest: &str) -> Wrapped {
    wrap_spans(&[Span::styled(text.to_string(), style)], width, Span::styled(indent_first.to_string(), style), Span::styled(indent_rest.to_string(), style))
}

/// Wrap one run of spans. The very first row gets the first indent, every other
/// row gets the rest indent. Each indent carries its own style. Words stay
/// whole unless a word is longer than a row.
pub fn wrap_spans(spans: &[Span<'static>], width: usize, indent_first: Span<'static>, indent_rest: Span<'static>) -> Wrapped {
    let width = width.max(4);
    // Every grapheme with its style and its byte offset.
    let mut items: Vec<(String, Style, usize)> = Vec::new();
    let mut byte = 0;
    for span in spans {
        for (offset, grapheme) in span.content.grapheme_indices(true) {
            items.push((grapheme.to_string(), span.style, byte + offset));
        }
        byte += span.content.len();
    }

    let mut out = Wrapped::default();
    // One logical line at a time, so a hard newline always breaks.
    let mut start = 0;
    while start <= items.len() {
        let end = items[start..].iter().position(|(g, _, _)| g == "\n").map(|p| start + p).unwrap_or(items.len());
        let logical_start = items.get(start).map(|(_, _, at)| *at).unwrap_or(byte);
        let indent = if out.is_empty() { &indent_first } else { &indent_rest };
        let rows = wrap_words(&items[start..end], width.saturating_sub(indent.width()), logical_start);
        for (row, (row_start, words)) in rows.into_iter().enumerate() {
            let mut line = vec![if row == 0 { indent.clone() } else { indent_rest.clone() }];
            line.extend(words);
            out.lines.push(Line::from(line));
            out.starts.push(row_start);
        }
        if end == items.len() {
            break;
        }
        start = end + 1;
    }
    if out.is_empty() {
        out.lines.push(Line::from(""));
        out.starts.push(0);
    }
    out
}

/// Greedy word wrap of one logical line. Each row is its first byte and its words.
fn wrap_words(items: &[(String, Style, usize)], width: usize, logical_start: usize) -> Vec<(usize, Vec<Span<'static>>)> {
    let width = width.max(1);
    let mut rows: Vec<(usize, Vec<Span<'static>>)> = vec![(logical_start, Vec::new())];
    let mut used = 0usize;
    let width_of = |part: &[(String, Style, usize)]| part.iter().map(|(g, _, _)| g.width()).sum::<usize>();
    let mut i = 0;
    while i < items.len() {
        let spaces_start = i;
        while i < items.len() && items[i].0 == " " {
            i += 1;
        }
        let spaces = &items[spaces_start..i];
        // Spaces at a wrap point carry nothing to the next row.
        if used + width_of(spaces) <= width {
            rows.last_mut().unwrap().1.extend(spaces.iter().cloned().map(|(g, style, _)| Span::styled(g, style)));
            used += width_of(spaces);
        }
        let word_start = i;
        while i < items.len() && items[i].0 != " " {
            i += 1;
        }
        let word = &items[word_start..i];
        let word_width = width_of(word);
        // A word that fits on a row of its own moves whole.
        if used + word_width > width && word_width <= width {
            trim(&mut rows);
            rows.push((word[0].2, Vec::new()));
            used = 0;
        }
        // A word longer than a row fills this row and runs on.
        for (grapheme, style, at) in word {
            let columns = grapheme.width();
            if used + columns > width {
                trim(&mut rows);
                rows.push((*at, Vec::new()));
                used = 0;
            }
            rows.last_mut().unwrap().1.push(Span::styled(grapheme.clone(), *style));
            used += columns;
        }
    }
    trim(&mut rows);
    // A row left with nothing by trailing spaces is not a row, unless it is the only one.
    if rows.len() > 1 && rows.last().is_some_and(|(_, words)| words.is_empty()) {
        rows.pop();
    }
    rows
}

/// Drop the spaces at the end of a finished row.
fn trim(rows: &mut [(usize, Vec<Span<'static>>)]) {
    if let Some((_, words)) = rows.last_mut() {
        while words.last().is_some_and(|s| s.content == " ") {
            words.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(w: &Wrapped) -> Vec<String> {
        w.lines.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn words_wrap_at_the_width_and_long_words_break() {
        let w = wrap("the quick brown fox jumps over the lazy dog", Style::default(), 16, "", "");
        assert_eq!(rows(&w), vec!["the quick brown", "fox jumps over", "the lazy dog"]);
        let w = wrap("abcdefghij_klmnopqrstuv", Style::default(), 10, "", "");
        assert_eq!(rows(&w), vec!["abcdefghij", "_klmnopqrs", "tuv"], "a word longer than the width breaks at the width");
    }

    #[test]
    fn a_hard_newline_always_breaks_and_each_row_knows_where_it_starts() {
        let text = "one two\nthree";
        let w = wrap(text, Style::default(), 40, "", "");
        assert_eq!(rows(&w), vec!["one two", "three"]);
        assert_eq!(w.starts, vec![0, 8], "the second row starts at the byte after the newline");
        let w = wrap("a\n\nb", Style::default(), 40, "", "");
        assert_eq!(rows(&w), vec!["a", "", "b"], "an empty line keeps its row");
        assert_eq!(w.starts, vec![0, 2, 3]);
    }

    #[test]
    fn the_first_row_and_the_rest_get_their_own_indent() {
        let w = wrap("aa bb cc dd ee ff", Style::default(), 10, "X ", "  ");
        assert_eq!(rows(&w), vec!["X aa bb cc", "  dd ee ff"], "eight columns fit after the indent");
    }

    #[test]
    fn a_wide_character_counts_as_two() {
        let w = wrap("日本語 の テキスト", Style::default(), 10, "", "");
        assert_eq!(rows(&w), vec!["日本語 の", "テキスト"]);
    }

    #[test]
    fn spans_keep_their_own_style() {
        let spans = vec![Span::raw("plain ".to_string()), Span::styled("bold words here".to_string(), Style::default().fg(ratatui::style::Color::Red))];
        let w = wrap_spans(&spans, 11, Span::raw(""), Span::raw(""));
        assert_eq!(rows(&w), vec!["plain bold", "words here"]);
        let first_word = |row: usize| w.lines[row].spans.iter().find(|s| !s.content.is_empty()).unwrap().style.fg;
        assert_eq!(first_word(1), Some(ratatui::style::Color::Red), "a wrapped word keeps its color");
        assert_eq!(first_word(0), None, "and so does the plain text");
    }

    #[test]
    fn the_cursor_position_lands_on_the_right_row_and_column() {
        let text = "one two three";
        let w = wrap(text, Style::default(), 12, "  ", "  ");
        assert_eq!(rows(&w), vec!["  one two", "  three"]);
        assert_eq!(w.position(text, 0, 2), (0, 2), "the start");
        assert_eq!(w.position(text, 3, 2), (0, 5), "after one");
        assert_eq!(w.position(text, 8, 2), (1, 2), "the start of the second row");
        assert_eq!(w.position(text, 13, 2), (1, 7), "the end");
        let multi = "ab\ncd";
        let w = wrap(multi, Style::default(), 20, "", "");
        assert_eq!(w.position(multi, 3, 0), (1, 0), "just after a newline is the next row");
        assert_eq!(w.position(multi, 1, 0), (0, 1));
        let tail = "ab\n";
        let w = wrap(tail, Style::default(), 20, "", "");
        assert_eq!(w.position(tail, 3, 4), (1, 4), "past the last newline is the empty last row, at its indent");
    }

    #[test]
    fn empty_text_is_one_empty_row() {
        let w = wrap("", Style::default(), 20, "", "");
        assert_eq!(w.len(), 1);
        assert_eq!(w.position("", 0, 3), (0, 3));
    }

    #[test]
    fn a_narrow_width_still_makes_progress() {
        let w = wrap("supercalifragilistic", Style::default(), 1, "", "");
        assert!(w.len() >= 3);
        assert_eq!(w.lines.iter().map(|l| l.to_string()).collect::<String>(), "supercalifragilistic", "nothing is lost");
    }
}

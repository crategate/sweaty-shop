//! The Catwalk and Micromanage. Every agent at a glance, then one agent in
//! full. Both are dark, so a change has something to flash against.
//! [shelf: sweaty-shop/manual/views-and-hotkeys]

use std::time::{Duration, Instant};

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block as Panel, Paragraph};
use ratatui::Frame;
use similar::{DiffOp, TextDiff};

use crate::highlight::{self, Token};
use crate::keymap::{Action, Section};
use crate::model::{Boss, Model, Thread};
use crate::theme::{blend, Theme};
use crate::views::{clock, count, cut, fade, fg, fill, heat_color, inside, keys, money, pad, state_color, state_word_color, status, tint, clip};
use crate::wrap::wrap;

/// A tile is never narrower than this.
const TILE_COLS: u16 = 36;
/// A tile is never shorter than this.
const TILE_ROWS: u16 = 8;
/// The reasoning column, as the designers set it.
const REASONING_COLS: u16 = 28;
/// The line number gutter. Wide enough for a big file.
const NUMBER: usize = 5;
/// The reasoning column keeps this much on screen.
const THINKING_CHARS: usize = 3_000;

fn token_color(token: Token, t: &Theme) -> Color {
    match token {
        Token::Kw => t.kw,
        Token::Str => t.string,
        Token::Comment => t.comment,
        Token::Num => t.num,
        Token::Func => t.func,
        Token::Typ => t.typ,
        Token::Op => t.op,
    }
}

/// Color of a state for the corner of a tile or a header. A two column bar,
/// the same bar the Shop Floor uses.
fn bar(thread: &Thread, t: &Theme, now: Instant, reduce_motion: bool) -> Span<'static> {
    Span::styled("  ", Style::new().bg(state_color(thread.state, t, now, reduce_motion)))
}

/// Name, state, and what the agent is doing right now.
fn headline(thread: &Thread, t: &Theme, now: Instant, reduce_motion: bool) -> Vec<Span<'static>> {
    vec![
        bar(thread, t, now, reduce_motion),
        Span::raw(" "),
        Span::styled(clip(&thread.name, 16), fg(t.emphasis)),
        Span::styled(format!(" {} ", thread.state.word()), fg(state_word_color(thread.state, t))),
        Span::styled(format!("  {}", clip(&thread.now, 60)), fg(if thread.state.working() { t.text } else { t.dim })),
    ]
}

/// Elapsed, turns against the cap, the context the provider metered, and the spend.
fn vitals(thread: &Thread, t: &Theme, now: Instant, turn_cap: u32) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    if thread.state.working() {
        spans.push(Span::styled(format!(" {} ", clock(thread.elapsed(now))), fg(t.dim)));
    }
    if thread.turns > 0 {
        spans.push(Span::styled(format!(" turn {} ", thread.turns), fg(heat_color(thread.turn_heat(turn_cap), t))));
    }
    if thread.context > 0 {
        spans.push(Span::styled(format!(" ctx {} ", count(thread.context)), fg(t.dim)));
    }
    if !thread.spent.is_zero() {
        spans.push(Span::styled(format!(" {} ", money(thread.spent)), fg(t.emphasis)));
    }
    spans
}

/// The waste flags, in words. Chuma's stop rules read the same signals.
fn flags(thread: &Thread, t: &Theme) -> Option<Span<'static>> {
    (!thread.flags.is_empty()).then(|| Span::styled(format!(" {}", thread.flags.join(", ")), fg(t.warn)))
}

// ---- Catwalk ----

pub fn catwalk(frame: &mut Frame, model: &mut Model, t: &Theme, now: Instant) {
    let Model { boss, live, vp } = model;
    let area = frame.area();
    fill(frame, area, t);
    let [head, body, status_rect] = Layout::vertical([Constraint::Length(1), Constraint::Min(3), Constraint::Length(1)]).areas(area);
    // The order is the order agents arrived in. A grid that never reorders is one you can read.
    let everyone: Vec<usize> = (0..live.threads.len()).filter(|&index| live.threads[index].has_work).collect();
    let cols = (body.width / TILE_COLS).max(1).min(everyone.len().max(1) as u16);
    let fit = (body.height / TILE_ROWS).max(1) as usize;
    let tiles: Vec<usize> = everyone.into_iter().take(cols as usize * fit).collect();
    vp.tiles = tiles.clone();
    vp.tile_cols = cols as usize;

    let running = live.threads.iter().filter(|thread| thread.state.working()).count();
    let waiting = live.tray.len();
    let mut title = vec![
        Span::styled(" Catwalk ", Style::new().fg(t.heading).add_modifier(Modifier::BOLD)),
        Span::styled(format!("  {} on the floor, {} running", tiles.len(), running), fg(t.dim)),
    ];
    if waiting > 0 {
        title.push(Span::styled(format!("   {waiting} need you"), fg(t.warn)));
    }
    frame.render_widget(Paragraph::new(Line::from(title)), head);
    let hint = Line::styled(
        format!(" {} micromanage   {} freeze   {} back ", keys(&boss.keymap, Section::Catwalk, Action::OpenAgent), keys(&boss.keymap, Section::Catwalk, Action::Freeze), keys(&boss.keymap, Section::Catwalk, Action::Back)),
        fg(t.dim),
    )
    .right_aligned();
    frame.render_widget(Paragraph::new(hint).right_aligned(), head);
    status(frame, status_rect, boss, live, t);

    if tiles.is_empty() {
        let words = Line::styled("nobody is on the floor yet. Write a brief on the desk", fg(t.dim));
        frame.render_widget(Paragraph::new(words).centered(), body);
        return;
    }
    let rows = tiles.len().div_ceil(cols as usize).max(1);
    let (tile_w, tile_h) = (body.width / cols, body.height / rows.min(fit) as u16);
    let selected = boss.tile.min(tiles.len().saturating_sub(1));
    for (at, &index) in tiles.iter().enumerate() {
        let (col, row) = ((at % cols as usize) as u16, (at / cols as usize) as u16);
        // The last column and the last row take what is left over.
        let width = if col + 1 == cols { body.width - tile_w * col } else { tile_w };
        let height = if row + 1 == rows as u16 { body.height - tile_h * row } else { tile_h };
        tile(frame, Rect::new(body.x + tile_w * col, body.y + tile_h * row, width, height), &live.threads[index], at == selected, t, now, boss.reduce_motion, boss.turn_cap);
    }
}

fn tile(frame: &mut Frame, rect: Rect, thread: &Thread, selected: bool, t: &Theme, now: Instant, reduce_motion: bool, turn_cap: u32) {
    let title = Line::from(headline(thread, t, now, reduce_motion));
    let block = Panel::bordered()
        .border_style(fg(if selected { t.border_focus } else { t.border }))
        .title_top(title)
        .title_bottom(flags(thread, t).map_or_else(Line::default, Line::from));
    frame.render_widget(block, rect);
    let inner = inside(rect);
    if inner.width < 4 || inner.height < 1 {
        return;
    }
    let width = inner.width as usize;
    // Three rows for what the agent is doing, then its numbers.
    let mut lines: Vec<Line<'static>> = wrap(&thread.now, fg(if thread.state.working() { t.text } else { t.dim }), width, "", "").lines.into_iter().take(3).collect();
    while lines.len() < 3 {
        lines.push(Line::from(""));
    }
    if inner.height as usize > lines.len() {
        lines.push(Line::from(cut(vitals(thread, t, now, turn_cap), width)));
    }
    frame.render_widget(Paragraph::new(Text::from(lines)), inner);
}

// ---- Micromanage ----

pub fn micromanage(frame: &mut Frame, model: &mut Model, t: &Theme, now: Instant) {
    let Model { boss, live, vp } = model;
    let area = frame.area();
    fill(frame, area, t);
    let [head, body, status_rect] = Layout::vertical([Constraint::Length(1), Constraint::Min(3), Constraint::Length(1)]).areas(area);
    let watched = boss.watch.min(live.threads.len().saturating_sub(1));
    status(frame, status_rect, boss, live, t);
    let Some(thread) = live.threads.get(watched) else {
        frame.render_widget(Paragraph::new(Line::styled("nobody to watch yet", fg(t.dim))), body);
        return;
    };
    // The vitals header.
    let frozen = boss.frozen.map(|since| format!(" frozen {}s ", now.saturating_duration_since(since).as_secs()));
    let mut head_line = headline(thread, t, now, boss.reduce_motion);
    head_line.extend(vitals(thread, t, now, boss.turn_cap));
    if let Some(flag) = flags(thread, t) {
        head_line.push(flag);
    }
    let head_line = cut(head_line, head.width.saturating_sub(18) as usize);
    let mut head_spans = vec![Span::raw(" ")];
    head_spans.extend(head_line);
    frame.render_widget(Paragraph::new(Line::from(head_spans)), head);
    let was_frozen = frozen.is_some();
    let state = Span::styled(frozen.unwrap_or_else(|| " live ".to_string()), fg(if was_frozen { t.warn } else { t.dim }));
    let hint = Line::from(vec![state, Span::styled(format!(" {} freeze ", keys(&boss.keymap, Section::Micromanage, Action::Freeze)), fg(t.dim))]).right_aligned();
    frame.render_widget(Paragraph::new(hint).right_aligned(), head);

    let [diff_rect, mind_rect] = Layout::horizontal([Constraint::Min(20), Constraint::Length(REASONING_COLS.min(body.width.saturating_sub(20).max(1)))]).areas(body);
    vp.watch_height = inside(diff_rect).height;
    diff_pane(frame, diff_rect, thread, boss, t, now);
    reasoning(frame, mind_rect, thread, t);
}

/// One row of a diff.
#[derive(Debug)]
enum Row {
    Hunk(String),
    /// The line number it had, or the one it gets.
    Ctx(u64, String),
    Del(u64, String),
    Add(u64, String),
}

impl Row {
    fn code(&self) -> Option<&str> {
        match self {
            Row::Ctx(_, text) | Row::Del(_, text) | Row::Add(_, text) => Some(text),
            Row::Hunk(_) => None,
        }
    }

    fn number(&self) -> Option<(u64, &'static str, fn(&Theme) -> Color)> {
        match self {
            Row::Ctx(number, _) => Some((*number, " ", |t| t.dim)),
            Row::Del(number, _) => Some((*number, "-", |t| t.error)),
            Row::Add(number, _) => Some((*number, "+", |t| t.ok)),
            Row::Hunk(_) => None,
        }
    }
}

fn hunk_text(row: &Row) -> &str {
    match row {
        Row::Hunk(text) => text,
        _ => "",
    }
}

/// Read a unified diff into rows. Anything else in the text is left out.
fn parse(patch: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    let (mut old, mut new) = (0u64, 0u64);
    for line in patch.lines() {
        match line.as_bytes().first() {
            Some(b'@') if line.starts_with("@@") => {
                // `@@ -10,4 +10,4 @@`. A lone number means one line.
                let mut starts = line.split_whitespace().filter_map(|word| word.trim_start_matches(['-', '+']).split(',').next().and_then(|start| start.parse::<u64>().ok()));
                old = starts.next().unwrap_or(old);
                new = starts.next().unwrap_or(new);
                rows.push(Row::Hunk(line.chars().take(24).collect()));
            }
            Some(b' ') => {
                rows.push(Row::Ctx(old, line[1..].to_string()));
                old += 1;
                new += 1;
            }
            Some(b'-') if !line.starts_with("--- ") => {
                rows.push(Row::Del(old, line[1..].to_string()));
                old += 1;
            }
            Some(b'+') if !line.starts_with("+++ ") => {
                rows.push(Row::Add(new, line[1..].to_string()));
                new += 1;
            }
            _ => {}
        }
    }
    rows
}

/// Which characters of a changed line are the change. A removed line and the
/// added line after it are read together. Byte offsets, per row index.
fn changed(rows: &[Row]) -> (Vec<Vec<(usize, usize)>>, Vec<Vec<(usize, usize)>>) {
    let mut removed = vec![Vec::new(); rows.len()];
    let mut added = vec![Vec::new(); rows.len()];
    // A character index to the byte where that character starts.
    let bytes = |text: &str| -> Vec<usize> { text.char_indices().map(|(at, _)| at).chain(std::iter::once(text.len())).collect() };
    for (index, pair) in rows.windows(2).enumerate() {
        let (Row::Del(_, before), Row::Add(_, after)) = (&pair[0], &pair[1]) else { continue };
        let (old_bytes, new_bytes) = (bytes(before), bytes(after));
        for op in TextDiff::from_chars(before, after).ops() {
            let (old, new) = match *op {
                DiffOp::Replace { old_index, old_len, new_index, new_len } => (Some(old_index..old_index + old_len), Some(new_index..new_index + new_len)),
                DiffOp::Delete { old_index, old_len, .. } => (Some(old_index..old_index + old_len), None),
                DiffOp::Insert { new_index, new_len, .. } => (None, Some(new_index..new_index + new_len)),
                DiffOp::Equal { .. } => continue,
            };
            if let Some(range) = old.filter(|range| !range.is_empty()) {
                removed[index].push((old_bytes[range.start], old_bytes[range.end]));
            }
            if let Some(range) = new.filter(|range| !range.is_empty()) {
                added[index + 1].push((new_bytes[range.start], new_bytes[range.end]));
            }
        }
    }
    (removed, added)
}

/// The background of a whole line while its flash lasts. An added line lightens
/// and a removed one is tinted red. Each fades in five steps.
fn line_flash(row: &Row, since: Instant, t: &Theme, now: Instant, reduce_motion: bool) -> Option<Style> {
    if now.saturating_duration_since(since) >= Duration::from_millis(t.flash_line_ms) {
        return None;
    }
    let step = if reduce_motion { 0.0 } else { fade(now, since, t.flash_line_ms) };
    match row {
        Row::Add(..) => Some(Style::new().bg(blend(t.flash_line, t.bg, step))),
        // A tint, not the full red. The text on it has to stay readable.
        Row::Del(..) => Some(Style::new().bg(blend(blend(t.flash_remove, t.bg, 0.78), t.bg, step))),
        _ => None,
    }
}

/// How the characters that changed look right now. They invert and fade. On an
/// added line what is left is an underline, so a frozen view still shows the change.
fn char_shade(row: &Row, style: Style, since: Instant, t: &Theme, now: Instant, reduce_motion: bool) -> Style {
    if !matches!(row, Row::Add(..) | Row::Del(..)) {
        return style;
    }
    if now.saturating_duration_since(since) >= Duration::from_millis(t.flash_char_ms) {
        return match row {
            Row::Add(..) => style.add_modifier(Modifier::UNDERLINED),
            _ => style,
        };
    }
    let step = if reduce_motion { 0.0 } else { fade(now, since, t.flash_char_ms) };
    match row {
        Row::Add(..) => Style::new().fg(blend(t.flash_char_text, t.text, step)).bg(blend(t.flash_char, t.bg, step)),
        _ => style.bg(blend(t.flash_remove, t.bg, 0.55 + 0.45 * step)),
    }
}

/// Styled code from one line and its color runs.
fn code_spans(text: &str, runs: &[(usize, Option<Token>)], t: &Theme) -> Vec<Span<'static>> {
    if runs.is_empty() {
        return vec![Span::styled(crate::views::clean(text), fg(t.text))];
    }
    let mut out = Vec::new();
    for (at, (start, token)) in runs.iter().enumerate() {
        let end = runs.get(at + 1).map_or(text.len(), |(next, _)| *next);
        let Some(piece) = text.get(*start..end) else { continue };
        out.push(Span::styled(crate::views::clean(piece), token.map_or_else(|| fg(t.text), |token| fg(token_color(token, t)))));
    }
    out
}

/// The file the agent touched, with what landed in it. The line number and the
/// sign column are reserved, so the code never shifts under them.
fn diff_pane(frame: &mut Frame, rect: Rect, thread: &Thread, boss: &Boss, t: &Theme, now: Instant) {
    let Some(patch) = &thread.patch else {
        frame.render_widget(Panel::bordered().border_style(fg(t.border)).title_top(Line::styled(" nothing touched yet ", fg(t.dim))), rect);
        return;
    };
    let title = Line::from(vec![
        Span::styled(clip(&patch.path, rect.width.saturating_sub(22) as usize), fg(t.emphasis)),
        Span::styled(format!("  +{} ", patch.added), fg(t.ok)),
        Span::styled(format!(" -{} ", patch.removed), fg(t.error)),
    ]);
    // The key says what it will do next, not what it just did.
    let toggle = keys(&boss.keymap, Section::Micromanage, Action::ToggleFullDiff);
    let mode = if boss.full_diff { format!(" {toggle} changes only ") } else { format!(" {toggle} full diff ") };
    frame.render_widget(
        Panel::bordered().border_style(fg(t.border)).title_top(title).title_bottom(Line::styled(mode, fg(t.dim)).right_aligned()),
        rect,
    );
    let inner = inside(rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let rows = parse(&patch.patch);
    let (removed, added) = changed(&rows);
    // Syntax colors come from the file, read in order so a string across lines holds.
    let texts: Vec<&str> = rows.iter().filter_map(Row::code).collect();
    let colors = highlight::highlight(highlight::extension(&patch.path), &texts);
    // Where each row sits among the code lines, for its colors.
    let mut code_at = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        code_at.push(if row.code().is_some() { rows[..index].iter().filter(|earlier| earlier.code().is_some()).count() } else { usize::MAX });
    }
    let shown: Vec<usize> = (0..rows.len()).filter(|&index| boss.full_diff || !matches!(rows[index], Row::Ctx(..))).collect();
    // Bottom means the end. Anything else is a row count from the top.
    let top = if boss.watch_offset == u16::MAX { shown.len().saturating_sub(inner.height as usize) } else { (boss.watch_offset as usize).min(shown.len().saturating_sub(inner.height as usize)) };
    let code_width = inner.width.saturating_sub(NUMBER as u16 + 3) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    for &index in shown.iter().skip(top).take(inner.height as usize) {
        let row = &rows[index];
        let flash = line_flash(row, patch.at, t, now, boss.reduce_motion);
        let mut spans = vec![Span::raw(" ")];
        match row.number() {
            // A hunk header. Where in the file this group of changes sits.
            None => spans.push(Span::styled(clip(hunk_text(row), code_width + NUMBER + 2), fg(t.comment))),
            Some((number, sign, color)) => {
                spans.push(Span::styled(format!("{number:>NUMBER$} "), fg(t.dim)));
                spans.push(Span::styled(sign, fg(color(t))));
                spans.push(Span::raw(" "));
                let text = row.code().unwrap_or("");
                let mut code = code_spans(text, colors.get(code_at[index]).map_or(&[], |runs| runs.as_slice()), t);
                if let Some(flash) = flash {
                    code = code.into_iter().map(|span| Span::styled(span.content, span.style.patch(flash))).collect();
                }
                let ranges: &[(usize, usize)] = match row {
                    Row::Add(..) => added.get(index).map_or(&[], |ranges| ranges.as_slice()),
                    Row::Del(..) => removed.get(index).map_or(&[], |ranges| ranges.as_slice()),
                    _ => &[],
                };
                code = tint(code, ranges, |style| char_shade(row, style, patch.at, t, now, boss.reduce_motion));
                spans.extend(cut(code, code_width));
            }
        }
        let mut line = Line::from(cut(spans, inner.width as usize));
        // Pad to the edge, so a line flash is the whole row and not only its text.
        if let Some(flash) = flash {
            line = pad(line, inner.width as usize, flash);
        }
        lines.push(line);
    }
    frame.render_widget(Paragraph::new(Text::from(lines)), inner);
}

/// The reasoning column. Dim violet, the tail of what the model is thinking.
fn reasoning(frame: &mut Frame, rect: Rect, thread: &Thread, t: &Theme) {
    frame.render_widget(Panel::bordered().border_style(fg(t.border)).title_top(Line::styled(" thinking ", fg(t.reasoning))), rect);
    let inner = inside(rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    if thread.reasoning.is_empty() {
        frame.render_widget(Paragraph::new(Line::styled("none on this model yet", fg(t.reasoning))), inner);
        return;
    }
    let wrapped = wrap(&clip_start(&thread.reasoning, THINKING_CHARS), fg(t.reasoning), inner.width as usize, "", "");
    let lines: Vec<Line<'static>> = wrapped.lines.into_iter().rev().take(inner.height as usize).rev().collect();
    frame.render_widget(Paragraph::new(Text::from(lines)), inner);
}

/// The last `budget` characters of a text, on a character boundary.
fn clip_start(text: &str, budget: usize) -> String {
    let count = text.chars().count();
    if count <= budget {
        return text.to_string();
    }
    text.chars().skip(count - budget).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use crate::keymap::Keymap;
    use crate::model::{AgentState, Live, Patch};

    const PATCH: &str = "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -10,4 +10,4 @@\n fn main() {\n-    let old = 1;\n+    let new = 2;\n }\n";
    /// A row as the pane draws it. The gutter, then the sign, then the code.
    const ADDED: &str = "    11 +     let new = 2;";
    const REMOVED: &str = "    11 -     let old = 1;";
    const CONTEXT: &str = "    10   fn main() {";

    fn theme() -> Theme {
        Theme::load(&sweatshop_core::config::Paths::detect(), "solarized-dark").unwrap()
    }

    fn model() -> Model {
        let dir = tempfile::tempdir().unwrap();
        let paths = sweatshop_core::config::Paths { config_dir: dir.path().to_path_buf(), ..sweatshop_core::config::Paths::detect() };
        let keymap = Keymap::load(&paths).unwrap();
        std::mem::forget(dir);
        let now = Instant::now();
        let mut thread = Thread::new("c-001".into(), "C-001", "glm-5.4", "high", now);
        thread.has_work = true;
        thread.state = AgentState::Running;
        thread.now = "edited, +1 -1".into();
        thread.patch = Some(Patch { path: "src/lib.rs".into(), patch: PATCH.into(), added: 1, removed: 1, at: now });
        thread.reasoning = "The old test expects one. Two is what the brief asked for.".into();
        thread.turns = 3;
        thread.context = 12_345;
        thread.spent = sweatshop_core::event::Charge::credits(0.5);
        let live = Live { threads: vec![thread], questions: vec![], tray: Vec::new(), notice: None, info: Default::default(), shift: "shift-1".into(), private: false, landed: None, intake: None, proposal: None, plan: None, goal: None };
        let mut model = Model::new(keymap, live, now, "solarized-light", "solarized-dark");
        model.boss.reduce_motion = false;
        model
    }

    fn draw(model: &mut Model, view: for<'a, 'b, 'c> fn(&'a mut ratatui::Frame, &'b mut Model, &'c Theme, Instant), width: u16, height: u16, now: Instant) -> (Vec<String>, ratatui::buffer::Buffer) {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| view(frame, model, &theme(), now)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let rows = (0..buffer.area.height)
            .map(|y| {
                let row: String = (0..buffer.area.width).map(|x| buffer[(x, y)].symbol()).collect();
                row.trim_end().to_string()
            })
            .collect();
        (rows, buffer)
    }

    #[test]
    fn a_patch_reads_into_rows_with_line_numbers() {
        let rows = parse(PATCH);
        assert_eq!(rows.len(), 5);
        assert!(matches!(&rows[0], Row::Hunk(_)));
        assert!(matches!(&rows[1], Row::Ctx(10, _)));
        assert!(matches!(&rows[2], Row::Del(11, _)));
        assert!(matches!(&rows[3], Row::Add(11, _)));
        assert!(matches!(&rows[4], Row::Ctx(12, _)));
        let lone = parse("@@ -3 +3 @@\n-a\n+b");
        assert!(matches!(&lone[1], Row::Del(3, _)) && matches!(&lone[2], Row::Add(3, _)), "a lone number is one line. {lone:?}");
    }

    fn piece<'a>(text: &'a str, ranges: &[(usize, usize)]) -> Vec<&'a str> {
        ranges.iter().map(|(a, b)| &text[*a..*b]).collect()
    }

    #[test]
    fn a_changed_line_pair_names_the_characters_that_changed() {
        let rows = parse(PATCH);
        let (removed, added) = changed(&rows);
        assert_eq!(piece(rows[2].code().unwrap(), &removed[2]), vec!["old", "1"]);
        assert_eq!(piece(rows[3].code().unwrap(), &added[3]), vec!["new", "2"]);
        let same = parse("@@ -1,1 +1,1 @@\n-one\n+one");
        let (removed, added) = changed(&same);
        assert!(removed[0].is_empty() && added[1].is_empty(), "the same text changed nothing");
    }

    #[test]
    fn code_gets_its_syntax_colors_and_a_plain_file_stays_plain() {
        let t = theme();
        let lines = ["let n = 42;"];
        let runs = highlight::highlight("rs", &lines);
        let spans = code_spans(lines[0], &runs[0], &t);
        assert!(spans.iter().any(|span| span.style.fg == Some(t.kw)) && spans.iter().any(|span| span.style.fg == Some(t.num)), "{spans:?}");
        assert_eq!(spans.iter().map(|span| span.content.to_string()).collect::<String>(), lines[0]);
        assert_eq!(code_spans("just words", &[], &t).len(), 1);
        assert_eq!(clip_start("héllo wörld", 5), "wörld");
        assert_eq!(clip_start("short", 50), "short");
    }

    #[test]
    fn the_catwalk_is_a_grid_in_the_order_agents_arrived() {
        let mut model = model();
        let now = Instant::now();
        let mut second = Thread::new("c-002".into(), "C-002", "glm-5.4", "high", now);
        second.has_work = true;
        second.state = AgentState::NeedsYou;
        model.live.threads.push(second);
        let (rows, _) = draw(&mut model, catwalk, 120, 24, now);
        assert!(rows[0].contains("Catwalk") && rows[0].contains("2 on the floor, 1 running"), "{rows:#?}");
        assert!(rows.iter().any(|row| row.contains("C-001") && row.contains("running")) && rows.iter().any(|row| row.contains("C-002") && row.contains("needs you")), "{rows:#?}");
        assert!(rows.iter().any(|row| row.contains("edited, +1 -1")), "the now line is on the tile. {rows:#?}");
        assert_eq!(model.vp.tiles, vec![0, 1], "the grid never reorders");
        assert_eq!(model.vp.tile_cols, 2);
        assert!(rows[23].contains("NORMAL"), "{rows:#?}");

        // An idle thread the boss picked never takes a tile.
        model.live.threads.push(Thread::new("chuma".into(), "Chuma", "glm-5.4", "high", now));
        let _ = draw(&mut model, catwalk, 120, 24, now);
        assert_eq!(model.vp.tiles, vec![0, 1]);
    }

    #[test]
    fn a_raised_question_is_its_own_tile_state_and_still_counts_as_running() {
        let mut model = model();
        let now = Instant::now();
        let mut second = Thread::new("c-002".into(), "C-002", "glm-5.4", "high", now);
        second.has_work = true;
        second.started = Some(now);
        second.state = AgentState::Asking;
        second.now = "asking. Does the ledger count a rerun?".into();
        model.live.threads.push(second);
        let (rows, buffer) = draw(&mut model, catwalk, 120, 24, now);
        let t = theme();
        assert!(rows[0].contains("2 on the floor, 2 running"), "a question is not a stop. {rows:#?}");
        assert!(rows.iter().any(|row| row.contains("C-002") && row.contains("asking") && row.contains("Does the ledger count a rerun?")), "{rows:#?}");
        let violet = buffer.content().iter().filter(|cell| cell.fg == t.ask).count();
        assert!(violet > 0, "the state is drawn in the ask color, never in another state's");
        // Micromanage shows the agent the boss picked, so pick the one that asked.
        model.boss.watch = 1;
        let (rows, _) = draw(&mut model, micromanage, 120, 24, now);
        assert!(rows.iter().any(|row| row.contains("C-002") && row.contains("asking") && row.contains("Does the ledger count a rerun?")), "micromanage shows the question. {rows:#?}");
    }

    #[test]
    fn micromanage_shows_the_diff_flashes_it_and_then_settles() {
        let mut model = model();
        let now = Instant::now();
        let t = theme();
        model.boss.view = crate::model::View::Micromanage;
        let (rows, buffer) = draw(&mut model, micromanage, 120, 24, now);
        assert!(rows[0].contains("C-001") && rows[0].contains("running") && rows[0].contains("turn 3") && rows[0].contains("ctx 12.3k") && rows[0].contains("0.500 credits"), "the vitals header. {rows:#?}");
        assert!(rows[1].contains("src/lib.rs") && rows[1].contains("+1") && rows[1].contains("-1"), "the file and what landed in it. {rows:#?}");
        let added = rows.iter().position(|row| row.contains(ADDED)).expect("the added line with its number and sign");
        assert!(rows.iter().any(|row| row.contains(REMOVED)), "{rows:#?}");
        assert!(!rows.iter().any(|row| row.contains(CONTEXT)), "the changed lines only, until d says otherwise. {rows:#?}");
        // Fresh, the rest of the added line is lit behind the code. The gutter stays as it was.
        let y = added as u16;
        let first_code = (0..buffer.area.width).find(|x| buffer[(*x, y)].symbol() == "l").unwrap();
        assert!(buffer[(first_code, y)].bg == t.flash_line, "the row flashes at the moment it lands. {:?}", rows[added]);
        assert_ne!(buffer[(2, y)].bg, t.flash_line, "the line number column is reserved and still");
        // Fresh, the added line is inverted on the characters that changed.
        let changed = (0..buffer.area.width).filter(|x| buffer[(*x, added as u16)].bg == t.flash_char).count();
        assert_eq!(changed, 4, "new and 2 are the four characters that changed");
        assert!(rows.iter().any(|row| row.contains("The old test expects one")), "the reasoning column. {rows:#?}");

        // Later, the flash is gone and an underline is what remains.
        let later = now + Duration::from_millis(2_000);
        let (_rows, buffer) = draw(&mut model, micromanage, 120, 24, later);
        assert!(!(0..buffer.area.width).any(|x| buffer[(x, added as u16)].bg == t.flash_char), "the inversion faded");
        let underlined = (0..buffer.area.width).filter(|x| buffer[(*x, added as u16)].modifier.contains(Modifier::UNDERLINED)).count();
        assert_eq!(underlined, 4, "the same four stay underlined");
        assert!(model.vp.watch_height > 0);
    }

    #[test]
    fn full_diff_shows_the_context_and_a_patch_that_never_came_says_so() {
        let mut model = model();
        let now = Instant::now();
        model.boss.full_diff = true;
        let (rows, _) = draw(&mut model, micromanage, 120, 24, now);
        assert!(rows.iter().any(|row| row.contains(CONTEXT)), "{rows:#?}");
        assert!(rows.iter().any(|row| row.contains("changes only")), "the key now offers the way back. {rows:#?}");

        model.live.threads[0].patch = None;
        let (rows, _) = draw(&mut model, micromanage, 120, 24, now);
        assert!(rows.iter().any(|row| row.contains("nothing touched yet")), "{rows:#?}");
    }
}

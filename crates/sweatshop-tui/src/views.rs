//! The Desk. Transcript, composer, Shop Floor, and the status line.
//!
//! Anything that floats, a hint, a notice, the tray, a picker, the cheatsheet,
//! is drawn inside the transcript's rectangle. Nothing the boss did not key can
//! reach the composer. [shelf: sweaty-shop/manual/views-and-hotkeys]

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block as Panel, Clear, Paragraph};
use ratatui::Frame;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::keymap::{cheatsheet, Action, Keymap, Section};
use crate::model::{commands_text, fuzzy, matched_positions, AgentState, Block, Boss, Focus, Heat, Live, Model, Mode, NOTICE_MS, Sheet, Thread, View};
use crate::theme::{blend, Theme};
use crate::wrap::{wrap, wrap_spans, Wrapped};

/// The floor becomes one line under this many columns.
const FLOOR_STRIP_COLS: u16 = 110;
/// The smallest and the widest the floor gutter gets.
const FLOOR_MIN: u16 = 24;
const FLOOR_MAX: u16 = 40;
/// The name column on the floor.
const FLOOR_NAME: usize = 12;
/// The state column on the floor. "needs you" is the longest word.
const FLOOR_STATE: usize = 10;

/// Where the animation clock starts. Phases are measured from here.
static START: OnceLock<Instant> = OnceLock::new();

/// 0 to 1 and back, once every `ms`. A shimmer, a pulse, or a blink reads it.
pub(crate) fn wave(now: Instant, ms: u64) -> f32 {
    let start = *START.get_or_init(Instant::now);
    let elapsed = now.saturating_duration_since(start).as_millis() as f64;
    0.5 - 0.5 * (std::f64::consts::TAU * elapsed / ms as f64).cos() as f32
}

/// Two swells and a long rest, once every `ms`. A knock at the door, and only
/// for a question the boss has not seen. Zero for most of the period.
pub(crate) fn knock(now: Instant, ms: u64) -> f32 {
    let start = *START.get_or_init(Instant::now);
    let elapsed = now.saturating_duration_since(start).as_millis() as f64;
    let phase = (elapsed % ms as f64) / ms as f64;
    let swell = |at: f64, width: f64| if (0.0..width).contains(&at) { 1.0 - (2.0 * at / width - 1.0).abs() } else { 0.0 };
    (swell(phase, 0.14) + swell(phase - 0.28, 0.14)) as f32
}

/// One wave in five steps, for a fade. 0 is fresh and 1 is finished.
pub(crate) fn fade(now: Instant, since: Instant, ms: u64) -> f32 {
    let age = now.saturating_duration_since(since).as_millis() as u64;
    (age * 5 / ms.max(1)).min(5) as f32 / 5.0
}

pub(crate) fn fg(color: Color) -> Style {
    Style::new().fg(color)
}

/// The color of a state right now. Motion is a change of color, never a glyph.
pub(crate) fn state_color(state: AgentState, t: &Theme, now: Instant, reduce_motion: bool) -> Color {
    let steady = state_word_color(state, t);
    if reduce_motion {
        return steady;
    }
    match state {
        // A slow shimmer, never quite gone.
        AgentState::Running => blend(steady, t.bg, 0.75 - 0.65 * wave(now, 2400)),
        // An orange pulse.
        AgentState::NeedsYou => blend(steady, t.bg, 0.8 - 0.7 * wave(now, 900)),
        // A double knock in violet. It rests, dips twice, and rests again.
        AgentState::Asking => blend(steady, t.bg, 0.9 - 0.8 * knock(now, 2600)),
        // A red blink.
        AgentState::Stalled => {
            if wave(now, 800) < 0.5 {
                steady
            } else {
                blend(steady, t.bg, 0.8)
            }
        }
        _ => steady,
    }
}

/// The word of a state, in the color it keeps when nothing moves.
pub(crate) fn state_word_color(state: AgentState, t: &Theme) -> Color {
    match state {
        AgentState::Running => t.running,
        AgentState::NeedsYou => t.warn,
        AgentState::Asking => t.ask,
        AgentState::Stalled => t.error,
        AgentState::Benched => t.wait,
        AgentState::Idle | AgentState::Done => t.dim,
    }
}

pub(crate) fn heat_color(heat: Heat, t: &Theme) -> Color {
    match heat {
        Heat::Plain => t.text,
        Heat::Warm => t.warn,
        Heat::Hot => t.error,
    }
}

/// The notation of the first key bound to an action, as the keymap spells it.
pub(crate) fn keys(keymap: &Keymap, section: Section, action: Action) -> String {
    keymap.section(section).iter().find(|c| c.action == action).map(|c| c.notation.clone()).unwrap_or_default()
}

/// Text without control characters. A page or a model can hand back anything,
/// and none of it steers the terminal.
pub(crate) fn clean(text: &str) -> String {
    text.chars().map(|c| if c == '\t' { ' ' } else if c.is_control() && c != '\n' { ' ' } else { c }).collect()
}

/// A name cut to a column's width. No grapheme is ever split.
pub(crate) fn clip(text: &str, width: usize) -> String {
    let mut out = String::new();
    for grapheme in text.graphemes(true) {
        if out.width() + grapheme.width() > width {
            break;
        }
        out.push_str(grapheme);
    }
    out
}

/// Cut styled text to a width.
pub(crate) fn cut(spans: Vec<Span<'static>>, width: usize) -> Vec<Span<'static>> {
    let total: usize = spans.iter().map(|span| span.width()).sum();
    if total <= width {
        return spans;
    }
    let mut out = Vec::with_capacity(spans.len());
    let mut left = width;
    for span in spans {
        let span_width = span.width();
        if left == 0 {
            break;
        }
        if span_width <= left {
            left -= span_width;
            out.push(span);
            continue;
        }
        // This one crosses the edge. Keep the graphemes that fit.
        out.push(Span::styled(clip(&span.content, left), span.style));
        break;
    }
    out
}

/// Pad a row to the width with a background, so a highlight is the whole row.
pub(crate) fn pad(mut row: Line<'static>, width: usize, style: Style) -> Line<'static> {
    if let Some(room) = width.checked_sub(row.width()) {
        if room > 0 {
            row.spans.push(Span::styled(" ".repeat(room), style));
        }
    }
    row
}

/// Minutes and seconds, or hours when it runs that long.
pub(crate) fn clock(duration: Duration) -> String {
    let secs = duration.as_secs();
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

/// A token count the way a person reads it. 12345 is 12.3k.
pub(crate) fn count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}m", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// A charge short enough for a tile or a status line.
pub(crate) fn money(charge: sweatshop_core::event::Charge) -> String {
    if charge.usd > 0.0 {
        format!("${:.4}", charge.usd)
    } else {
        format!("{:.3} credits", charge.credits)
    }
}

fn same_char(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

/// Where `needle` occurs in `hay`, ignoring case. Byte offsets.
pub(crate) fn find_all(hay: &str, needle: &str) -> Vec<usize> {
    let mut out = Vec::new();
    scan(hay, needle, &mut |at| {
        out.push(at);
        true
    });
    out
}

/// Whether `needle` occurs in `hay`, ignoring case.
pub(crate) fn contains(hay: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let mut found = false;
    scan(hay, needle, &mut |_| {
        found = true;
        false
    });
    found
}

/// Call `on` at every match. It stops when `on` says false. ASCII needles scan
/// bytes, the rest scan characters.
fn scan(hay: &str, needle: &str, on: &mut dyn FnMut(usize) -> bool) {
    let Some(&first) = needle.as_bytes().first() else { return };
    if needle.len() > hay.len() {
        return;
    }
    let ascii = needle.is_ascii();
    let bytes = hay.as_bytes();
    let mut from = 0;
    while from + needle.len() <= hay.len() {
        let found = if ascii {
            bytes[from..hay.len() - needle.len() + 1].iter().position(|b| b.eq_ignore_ascii_case(&first)).map(|at| from + at)
        } else {
            let first_char = needle.chars().next().unwrap_or(first as char);
            hay[from..].char_indices().find(|(_, c)| same_char(*c, first_char)).map(|(at, _)| from + at)
        };
        let Some(at) = found else { return };
        let Some(part) = hay.get(at..at + needle.len()) else {
            from = at + 1;
            continue;
        };
        let hits = if ascii {
            part.eq_ignore_ascii_case(needle)
        } else {
            let mut a = part.chars();
            let mut b = needle.chars();
            loop {
                match (a.next(), b.next()) {
                    (Some(x), Some(y)) if same_char(x, y) => {}
                    (None, None) => break true,
                    _ => break false,
                }
            }
        };
        if hits && !on(at) {
            return;
        }
        from = at + hay[at..].chars().next().map_or(1, char::len_utf8);
    }
}

/// Restyle the pieces of styled text that start inside a range. The edges of
/// every range cut the spans, so a highlight lands on characters and never on
/// a whole span that happens to overlap.
pub(crate) fn tint(spans: Vec<Span<'static>>, ranges: &[(usize, usize)], shade: impl Fn(Style) -> Style) -> Vec<Span<'static>> {
    if ranges.is_empty() {
        return spans;
    }
    let mut out: Vec<Span<'static>> = Vec::new();
    let mut at = 0usize;
    for span in spans {
        let (start, end) = (at, at + span.content.len());
        let mut edges = vec![start];
        for (a, b) in ranges {
            for edge in [*a, *b] {
                if edge > start && edge < end {
                    edges.push(edge);
                }
            }
        }
        edges.push(end);
        edges.sort_unstable();
        edges.dedup();
        for pair in edges.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let inside = ranges.iter().any(|(from, to)| *from <= a && a < *to);
            let piece = Span::styled(span.content[a - start..b - start].to_string(), if inside { shade(span.style) } else { span.style });
            // Neighbors that look alike are one span.
            if let Some(last) = out.last_mut() {
                if last.style == piece.style {
                    last.content.to_mut().push_str(&piece.content);
                    continue;
                }
            }
            out.push(piece);
        }
        at = end;
    }
    out
}

/// Light up every match on a row. The row holding the current hit is stronger.
fn mark(row: &mut Line<'static>, needle: &str, hit: Style, current: Option<Style>) {
    let text = row.to_string();
    let hits = find_all(&text, needle);
    if hits.is_empty() {
        return;
    }
    let ranges: Vec<(usize, usize)> = hits.iter().map(|at| (*at, at + needle.len())).collect();
    let style = current.unwrap_or(hit);
    row.spans = tint(std::mem::take(&mut row.spans), &ranges, |original| original.patch(style));
}

/// Light up the letters a query matched in one piece of a row.
fn lit(text: &str, ats: &[usize], plain: Style, hit: Style) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    for matched in ats {
        let Some(ch) = text[*matched..].chars().next() else { continue };
        let end = matched + ch.len_utf8();
        if *matched > at {
            out.push(Span::styled(text[at..*matched].to_string(), plain));
        }
        out.push(Span::styled(ch.to_string(), hit));
        at = end;
    }
    if at < text.len() {
        out.push(Span::styled(text[at..].to_string(), plain));
    }
    out
}

/// Fill a whole area with the theme, so no cell of an earlier view survives.
pub(crate) fn fill(frame: &mut Frame, area: Rect, t: &Theme) {
    frame.render_widget(Panel::new().style(Style::new().bg(t.bg).fg(t.text)), area);
}

/// A bordered box inside `room`, sitting at its bottom left. Never wider or
/// taller than the room. Returns the box, borders included.
pub(crate) fn boxed(frame: &mut Frame, room: Rect, want: (u16, u16), t: &Theme, top: Line<'static>, bottom: Option<Line<'static>>) -> Rect {
    let width = want.0.clamp(8, room.width.saturating_sub(2).max(8));
    let height = want.1.clamp(3, room.height.max(3));
    let area = Rect::new(room.x + 1, room.bottom().saturating_sub(height), width, height);
    frame.render_widget(Clear, area);
    let block = Panel::bordered()
        .border_style(fg(t.border))
        .style(Style::new().bg(t.bg).fg(t.text))
        .title_top(top)
        .title_bottom(bottom.unwrap_or_default());
    frame.render_widget(block, area);
    area
}

/// The rows of a bordered box, inside its borders.
pub(crate) fn inside(area: Rect) -> Rect {
    area.inner(Margin::new(1, 1))
}

/// The first row of a window that keeps `selected` in view, near the middle.
pub(crate) fn window_top(selected: usize, len: usize, rows: usize) -> usize {
    if len <= rows || selected < rows / 2 {
        0
    } else if selected + rows / 2 >= len {
        len - rows
    } else {
        selected - rows / 2
    }
}

// ---- the Desk ----

/// What the last draw saw of the transcript.
pub struct Seen {
    pub total: u16,
    pub top: u16,
    pub block_lines: Vec<(usize, u16)>,
    pub search_lines: Vec<u16>,
}

pub fn desk(frame: &mut Frame, model: &mut Model, t: &Theme, now: Instant) {
    let Model { boss, live, vp } = model;
    let area = frame.area();
    fill(frame, area, t);

    // The composer grows with its draft and stops at a third of the screen.
    let draft = draft_rows(boss, area.width.saturating_sub(2) as usize, (area.height / 3).clamp(4, 14) as usize, t);
    let composer_height = (draft.rows as u16 + 2).clamp(3, draft.room as u16 + 2);
    let [body, composer_rect, status_rect] = Layout::vertical([Constraint::Min(3), Constraint::Length(composer_height), Constraint::Length(1)]).areas(area);
    let (transcript_rect, floor_rect) = floor_rect(body, boss.floor_open, area.width);
    let seen = transcript(frame, transcript_rect, boss, live, t, now);
    vp.total = seen.total;
    vp.height = transcript_rect.height;
    vp.offset = seen.top;
    vp.block_lines = seen.block_lines;
    vp.search_lines = seen.search_lines;
    shop_floor(frame, floor_rect, boss, live, t, now);
    composer_box(frame, composer_rect, draft, boss, live, t);
    status(frame, status_rect, boss, live, t);
    overlays(frame, transcript_rect, body, boss, live, t, now);
}

fn floor_rect(body: Rect, open: bool, cols: u16) -> (Rect, Rect) {
    if !open {
        return (body, Rect::new(0, 0, 0, 0));
    }
    if cols < FLOOR_STRIP_COLS {
        let [transcript, strip] = Layout::vertical([Constraint::Min(2), Constraint::Length(1)]).areas(body);
        (transcript, strip)
    } else {
        let width = (body.width / 4).clamp(FLOOR_MIN, FLOOR_MAX);
        let [transcript, gutter] = Layout::horizontal([Constraint::Min(40), Constraint::Length(width)]).areas(body);
        (transcript, gutter)
    }
}

// ---- transcript ----

/// Wrap one landed block. Its lines are cached by the thread and never change.
fn wrap_block(block: &Block, width: usize, t: &Theme) -> Wrapped {
    match block {
        Block::User { text, .. } => wrap_spans(
            &[Span::styled(clean(text), fg(t.emphasis))],
            width,
            Span::styled("you ", fg(t.boss)),
            Span::styled("    ", fg(t.dim)),
        ),
        Block::Assistant { text, .. } => wrap(&clean(text), fg(t.staff), width, "  ", "  "),
        Block::Tool { tool, ok, summary } => {
            let mut spans = Vec::new();
            if !ok {
                spans.push(Span::styled("failed ", fg(t.error)));
            }
            spans.push(Span::styled(clean(tool), fg(if *ok { t.tool } else { t.error })));
            spans.push(Span::styled(format!("  {}", clean(summary)), fg(if *ok { t.dim } else { t.text })));
            wrap_spans(&spans, width, Span::raw(""), Span::styled("  ", fg(t.dim)))
        }
        Block::File { path, added, removed } => {
            let mut spans = vec![Span::styled(clean(path), fg(t.staff)), Span::styled(format!("  +{added}"), fg(t.ok))];
            if *removed > 0 {
                spans.push(Span::styled(format!(" -{removed}"), fg(t.error)));
            }
            wrap_spans(&spans, width, Span::raw(""), Span::styled("  ", fg(t.dim)))
        }
        Block::SignOff { title, detail, resolved, .. } => {
            let mut out = wrap_spans(
                &[Span::styled("needs you  ", fg(t.warn)), Span::styled(clean(title), fg(t.emphasis))],
                width,
                Span::styled("  ", fg(t.dim)),
                Span::styled("            ", fg(t.dim)),
            );
            if !detail.is_empty() {
                out.extend(wrap(&clean(detail), fg(t.text), width, "    ", "    "));
            }
            if let Some(approved) = resolved {
                let (word, color) = if *approved { ("approved", t.ok) } else { ("declined", t.error) };
                out.extend(wrap(word, fg(color), width, "    ", "    "));
            }
            out
        }
        Block::Question { ask, default } => {
            let mut out = wrap_spans(
                &[Span::styled("asking     ", fg(t.ask)), Span::styled(clean(ask), fg(t.emphasis))],
                width,
                Span::styled("  ", fg(t.dim)),
                Span::styled("            ", fg(t.dim)),
            );
            out.extend(wrap(&format!("going with  {}", clean(default)), fg(t.dim), width, "    ", "    "));
            out
        }
        Block::Note { text } => wrap(&clean(text), fg(t.dim), width, "  ", "  "),
    }
}

impl Wrapped {
    /// One block built from several wraps.
    fn extend(&mut self, other: Wrapped) {
        self.lines.extend(other.lines);
        self.starts.extend(other.starts);
    }
}

/// A stream character that just arrived is inverted. The inversion fades.
fn fresh(since: Instant, t: &Theme, now: Instant, reduce_motion: bool, base: Color) -> Style {
    if now.saturating_duration_since(since) >= Duration::from_millis(t.flash_char_ms) {
        return fg(base);
    }
    if reduce_motion {
        return Style::new().fg(t.flash_char_text).bg(t.flash_char);
    }
    let step = fade(now, since, t.flash_char_ms);
    Style::new().fg(blend(t.flash_char_text, base, step)).bg(blend(t.flash_char, t.bg, step))
}

/// A block that just landed keeps a background for a moment. It fades.
fn line_flash(since: Instant, t: &Theme, now: Instant, reduce_motion: bool) -> Option<Style> {
    if now.saturating_duration_since(since) >= Duration::from_millis(t.flash_line_ms) {
        return None;
    }
    let bg = if reduce_motion { t.flash_line } else { blend(t.flash_line, t.bg, fade(now, since, t.flash_line_ms)) };
    Some(Style::new().bg(bg))
}

/// The reply on its way in, cut to its tail. Characters that just arrived are
/// inverted, and a cursor block marks where the stream is.
fn wrap_live(thread: &Thread, width: usize, t: &Theme, now: Instant, reduce_motion: bool) -> Wrapped {
    let from = thread.live_from();
    let text = &thread.live_text[from..];
    let plain = fg(t.staff);
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut start = 0usize;
    let mut style = plain;
    for (at, since) in thread.marks.iter().copied() {
        if at <= from {
            continue;
        }
        let at = at - from;
        if at >= text.len() {
            break;
        }
        if at > start {
            spans.push(Span::styled(text[start..at].to_string(), style));
            start = at;
        }
        style = fresh(since, t, now, reduce_motion, t.staff);
    }
    if start < text.len() {
        spans.push(Span::styled(text[start..].to_string(), style));
    }
    // Neighbors that look alike are one span.
    let mut merged: Vec<Span<'static>> = Vec::new();
    for span in spans {
        if let Some(last) = merged.last_mut() {
            if last.style == span.style {
                last.content.to_mut().push_str(&span.content);
                continue;
            }
        }
        merged.push(span);
    }
    let mut out = wrap_spans(&merged, width, Span::styled("  ", fg(t.dim)), Span::styled("  ", fg(t.dim)));
    if thread.state.working() && (reduce_motion || wave(now, 1060) < 0.5) {
        if let Some(last) = out.lines.last_mut() {
            last.spans.push(Span::styled(" ", Style::new().bg(t.running).fg(t.bg)));
        }
    }
    out
}

/// Whether any field of a block holds the query. Only a block that passes this
/// is searched row by row, so a search costs nothing on the rest.
fn block_matches(block: &Block, needle: &str) -> bool {
    match block {
        Block::User { text, .. } | Block::Assistant { text, .. } | Block::Note { text } => contains(text, needle),
        Block::Tool { tool, summary, .. } => contains(tool, needle) || contains(summary, needle),
        Block::File { path, .. } => contains(path, needle),
        Block::SignOff { title, detail, .. } => contains(title, needle) || contains(detail, needle),
        Block::Question { ask, default } => contains(ask, needle) || contains(default, needle),
    }
}

enum Source {
    Block(usize),
    Live,
    Hello,
}

struct Segment {
    start: usize,
    rows: usize,
    source: Source,
}

/// What an empty desk says. The keys come from the keymap, so they cannot drift.
fn hello(boss: &Boss, live: &Live, t: &Theme) -> Vec<Line<'static>> {
    let key = |action| Span::styled(format!("  {:<11}", keys(&boss.keymap, Section::Normal, action)), fg(t.boss));
    let text = |words: &str| Span::styled(words.to_string(), fg(t.text));
    vec![
        Line::from(""),
        Line::styled("  Sweaty Shop", Style::new().fg(t.heading).add_modifier(Modifier::BOLD)),
        Line::styled(format!("  {}", live.info.project), fg(t.dim)),
        Line::from(""),
        Line::from(vec![key(Action::Insert), text("write a brief")]),
        Line::from(vec![key(Action::Send), text("send it. Esc leaves insert first")]),
        Line::from(vec![key(Action::Command), text("commands. :agent chuma talks to the foreman")]),
        Line::from(vec![key(Action::Plan), text("turn the draft into a work order")]),
        Line::from(vec![key(Action::Settings), text("settings and API keys")]),
        Line::from(vec![key(Action::Catwalk), text("every agent live")]),
        Line::from(vec![key(Action::Cheatsheet), text("every key")]),
    ]
}

fn transcript(frame: &mut Frame, rect: Rect, boss: &Boss, live: &mut Live, t: &Theme, now: Instant) -> Seen {
    let width = rect.width as usize;
    let query = boss.search.as_deref().filter(|q| !q.is_empty());
    let mut segments: Vec<Segment> = Vec::new();
    let mut block_lines = Vec::new();
    let mut search_lines = Vec::new();
    let mut live_wrapped = Wrapped::default();
    let mut welcome: Option<Vec<Line<'static>>> = None;
    let mut at = 0usize;

    // Plan every row. Landed blocks are wrapped once per width and cached.
    if let Some(thread) = live.threads.get_mut(boss.cursor) {
        thread.cache.resize(thread.blocks.len(), None);
        let count = thread.blocks.len();
        for index in 0..count {
            if !thread.cache[index].as_ref().is_some_and(|(cached, _)| *cached as usize == width) {
                thread.cache[index] = Some((width as u16, wrap_block(&thread.blocks[index], width, t)));
            }
            let rows = thread.cache[index].as_ref().map_or(1, |(_, wrapped)| wrapped.len());
            // A blank row between blocks.
            if at > 0 {
                at += 1;
            }
            block_lines.push((index, at as u16));
            if query.is_some_and(|q| block_matches(&thread.blocks[index], q)) {
                if let Some((_, wrapped)) = &thread.cache[index] {
                    for (row, line) in wrapped.lines.iter().enumerate() {
                        if query.is_some_and(|q| contains(&line.to_string(), q)) {
                            search_lines.push((at + row) as u16);
                        }
                    }
                }
            }
            segments.push(Segment { start: at, rows, source: Source::Block(index) });
            at += rows;
        }
        if !thread.live_text.is_empty() {
            live_wrapped = wrap_live(thread, width, t, now, boss.reduce_motion);
            if at > 0 {
                at += 1;
            }
            block_lines.push((usize::MAX, at as u16));
            if let Some(q) = query {
                for (row, line) in live_wrapped.lines.iter().enumerate() {
                    if contains(&line.to_string(), q) {
                        search_lines.push((at + row) as u16);
                    }
                }
            }
            segments.push(Segment { start: at, rows: live_wrapped.len(), source: Source::Live });
            at += live_wrapped.len();
        }
    }
    if at == 0 {
        let lines = hello(boss, live, t);
        at = lines.len();
        segments.push(Segment { start: 0, rows: at, source: Source::Hello });
        welcome = Some(lines);
    }

    let total = at.min(u16::MAX as usize) as u16;
    let height = rect.height.min(total) as usize;
    let top = if boss.follow { total.saturating_sub(rect.height) } else { boss.offset.min(total.saturating_sub(rect.height)) } as usize;
    let bottom = (top + height).min(at);
    let current = search_lines.get(boss.search_hit).copied();
    let thread = live.threads.get(boss.cursor);
    let hit = Style::new().bg(t.selection);
    let strong = Style::new().bg(t.heading).fg(t.bg);
    // Only the rows on screen are copied out of the caches.
    let mut lines: Vec<Line<'static>> = (0..height).map(|_| Line::from("")).collect();
    for segment in &segments {
        let from = segment.start.max(top);
        let to = (segment.start + segment.rows).min(bottom);
        for line_at in from..to {
            let row_index = line_at - segment.start;
            let mut row = match segment.source {
                Source::Block(index) => thread.and_then(|thread| thread.cache.get(index)).and_then(|cached| cached.as_ref()).map_or_else(Line::default, |(_, wrapped)| wrapped.lines[row_index].clone()),
                Source::Live => live_wrapped.lines[row_index].clone(),
                Source::Hello => welcome.as_ref().map_or_else(Line::default, |lines| lines[row_index].clone()),
            };
            if let Source::Block(index) = segment.source {
                if let Some(flash) = thread.and_then(|thread| thread.times.get(index)).and_then(|since| line_flash(*since, t, now, boss.reduce_motion)) {
                    for span in &mut row.spans {
                        span.style = span.style.patch(flash);
                    }
                    row = pad(row, width, flash);
                }
            }
            if let Some(q) = query {
                if search_lines.binary_search(&(line_at as u16)).is_ok() {
                    mark(&mut row, q, hit, (Some(line_at as u16) == current).then_some(strong));
                }
            }
            lines[line_at - top] = row;
        }
    }
    frame.render_widget(Paragraph::new(Text::from(lines)), rect);
    Seen { total, top: top as u16, block_lines, search_lines }
}

// ---- composer ----

/// The part of a draft around its cursor. Up to `rows` logical lines each way,
/// and never more than a screen of characters each way, so a giant paste costs
/// what a short draft costs.
fn window(text: &str, cursor: usize, rows: usize, width: usize) -> (usize, usize) {
    let bytes = text.as_bytes();
    let mut start = cursor;
    let mut newlines = 0usize;
    while start > 0 && newlines < rows {
        start -= 1;
        if bytes[start] == b'\n' {
            newlines += 1;
        }
    }
    if start > 0 && bytes[start] == b'\n' {
        start += 1;
    }
    let budget = rows * width.max(8);
    if cursor - start > budget && text[start..cursor].chars().count() > budget {
        let mut at = cursor;
        for ch in text[..cursor].chars().rev().take(budget) {
            at -= ch.len_utf8();
        }
        start = at;
        // A line start inside the budget beats a cut in the middle of one.
        if let Some(nl) = text[start..cursor].find('\n') {
            start += nl + 1;
        }
    }
    let mut end = cursor;
    let mut newlines = 0usize;
    while end < text.len() && newlines < rows {
        let step = text[end..].chars().next().map_or(1, char::len_utf8);
        end += step;
        if bytes[end - 1] == b'\n' {
            newlines += 1;
        }
    }
    if end - cursor > budget && text[cursor..end].chars().count() > budget {
        end = cursor + text[cursor..].chars().take(budget).map(char::len_utf8).sum::<usize>();
    }
    (start, end)
}

pub struct Draft {
    pub shown: Wrapped,
    pub row: usize,
    pub col: usize,
    pub rows: usize,
    pub room: usize,
}

fn draft_rows(boss: &Boss, width: usize, room: usize, t: &Theme) -> Draft {
    let (start, end) = window(&boss.composer.text, boss.composer.cursor, room, width);
    let shown = &boss.composer.text[start..end];
    let wrapped = wrap(shown, fg(t.text), width, "", "");
    let (row, col) = wrapped.position(shown, boss.composer.cursor - start, 0);
    Draft { rows: wrapped.len().clamp(1, room), shown: wrapped, row, col, room }
}

/// Where the boss writes. Nothing draws over it and nothing moves it.
fn composer_box(frame: &mut Frame, rect: Rect, draft: Draft, boss: &Boss, live: &Live, t: &Theme) {
    let focus = boss.focus == Focus::Composer || boss.mode != Mode::Normal;
    let mut title = Vec::new();
    match live.threads.get(boss.cursor) {
        Some(thread) => {
            title.push(Span::styled(clip(&thread.name, 20), fg(t.emphasis)));
            if thread.model.is_empty() {
                title.push(Span::styled("  no model yet, :model picks one", fg(t.warn)));
            } else {
                title.push(Span::styled(format!("  {}  {}", thread.model, thread.effort), fg(t.dim)));
                if thread.persona > 0.0 {
                    title.push(Span::styled(format!("  persona {:.1}", thread.persona), fg(t.dim)));
                }
            }
        }
        None => title.push(Span::styled("nobody yet, :agent picks who", fg(t.dim))),
    }
    let hint = if boss.composer.text.is_empty() {
        format!(" {} writes ", keys(&boss.keymap, Section::Normal, Action::Insert))
    } else if boss.mode == Mode::Insert {
        " Esc, then Enter sends ".to_string()
    } else {
        format!(" {} sends ", keys(&boss.keymap, Section::Normal, Action::Send))
    };
    let block = Panel::bordered()
        .border_style(fg(if focus { t.border_focus } else { t.border }))
        .title_top(Line::from(title))
        .title_top(Line::styled(hint, fg(t.dim)).right_aligned());
    frame.render_widget(block, rect);
    let inner = inside(rect);
    let height = inner.height as usize;
    let top = draft.row.saturating_add(1).saturating_sub(height).min(draft.shown.len().saturating_sub(height));
    let lines: Vec<Line<'static>> = draft.shown.lines.iter().skip(top).take(height).cloned().collect();
    frame.render_widget(Paragraph::new(Text::from(lines)), inner);
    if focus && inner.width > 0 && inner.height > 0 {
        let col = draft.col.min(inner.width as usize - 1) as u16;
        frame.set_cursor_position((inner.x + col, inner.y + (draft.row - top) as u16));
    }
}

// ---- Shop Floor ----

fn shop_floor(frame: &mut Frame, rect: Rect, boss: &Boss, live: &Live, t: &Theme, now: Instant) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let rows = live.floor_rows();
    if rect.height > 1 {
        gutter(frame, rect, &rows, boss, live, t, now);
    } else {
        strip(frame, rect, &rows, boss, live, t, now);
    }
}

/// One row per agent. Trouble sorts to the top and never reorders while it is
/// the same trouble.
fn gutter(frame: &mut Frame, rect: Rect, rows: &[usize], boss: &Boss, live: &Live, t: &Theme, now: Instant) {
    let waiting = live.tray.len();
    let top_title = match waiting {
        0 => Line::styled(" Shop Floor ", fg(t.dim)),
        n => Line::styled(format!(" Shop Floor, {n} need you "), fg(t.warn)),
    };
    // The shift's spend sits at the foot of the floor, once there is some.
    let bottom = if live.total().is_zero() { Line::from("") } else { Line::styled(format!(" {} ", money(live.total())), fg(t.emphasis)).right_aligned() };
    frame.render_widget(Panel::bordered().border_style(fg(t.border)).title_top(top_title).title_bottom(bottom), rect);
    let inner = inside(rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    if rows.is_empty() {
        let words = format!("nobody yet. {} writes a brief", keys(&boss.keymap, Section::Normal, Action::Insert));
        frame.render_widget(Paragraph::new(Line::styled(words, fg(t.dim))), inner);
        return;
    }
    let width = inner.width as usize;
    let height = inner.height as usize;
    let top = window_top(boss.floor_cursor, rows.len(), height);
    let focus = boss.focus == Focus::Floor;
    let mut lines = Vec::new();
    for (row, &index) in rows.iter().enumerate().skip(top).take(height) {
        let thread = &live.threads[index];
        let bar = Span::styled("  ", Style::new().bg(state_color(thread.state, t, now, boss.reduce_motion)));
        let name = Span::styled(clip(&thread.name, FLOOR_NAME - 1), fg(if index == boss.cursor { t.emphasis } else { t.text }));
        let word = Span::styled(format!("{:<FLOOR_STATE$}", thread.state.word()), fg(state_word_color(thread.state, t)));
        let room = width.saturating_sub(2 + FLOOR_NAME + FLOOR_STATE);
        let mut spans = vec![bar, name, Span::raw(" "), word];
        if room >= 8 {
            spans.push(Span::styled(clip(&thread.now, room - 1), fg(if thread.state.working() { t.text } else { t.dim })));
        }
        let mut line = Line::from(cut(spans, width));
        if focus && row == boss.floor_cursor {
            let selection = Style::new().bg(t.selection);
            for span in &mut line.spans {
                // The state bar keeps its own color. Color is never the only signal,
                // and the selection is the row's whole background.
                if span.style.bg.is_none() {
                    span.style = span.style.patch(selection);
                }
            }
            line = pad(line, width, selection);
        }
        lines.push(line);
    }
    frame.render_widget(Paragraph::new(Text::from(lines)), inner);
}

/// Under 110 columns the floor is one line. Trouble first, cut to the width.
fn strip(frame: &mut Frame, rect: Rect, rows: &[usize], boss: &Boss, live: &Live, t: &Theme, now: Instant) {
    frame.render_widget(Panel::new().style(Style::new().bg(t.bg).fg(t.text)), rect);
    let width = rect.width as usize;
    let lead = Span::styled("floor  ", fg(t.dim));
    if rows.is_empty() {
        frame.render_widget(Paragraph::new(Line::from(lead)), rect);
        return;
    }
    // Each pair and its width, so the window can count what fits.
    let pairs: Vec<(usize, Vec<Span<'static>>)> = rows
        .iter()
        .map(|&index| {
            let thread = &live.threads[index];
            let name = clip(&thread.name, 10);
            let word = thread.state.word();
            let width = name.width() + 1 + word.len();
            let spans = vec![
                Span::styled(name, fg(if index == boss.cursor { t.emphasis } else { t.text })),
                Span::raw(" "),
                Span::styled(word.to_string(), fg(state_word_color(thread.state, t))),
                Span::styled("  ", Style::new().bg(state_color(thread.state, t, now, boss.reduce_motion))),
            ];
            (width + 2, spans)
        })
        .collect();
    let focus = boss.focus == Focus::Floor;
    let fit = {
        let mut used = lead.width();
        let mut fit = 0usize;
        for (pair_width, _) in &pairs {
            if used + pair_width > width {
                break;
            }
            used += pair_width;
            fit += 1;
        }
        fit.max(1)
    };
    let top = window_top(boss.floor_cursor, rows.len(), fit);
    let mut spans = vec![lead];
    for (row, (_, pair)) in pairs.iter().enumerate().skip(top) {
        let mut pair = pair.clone();
        if focus && row == boss.floor_cursor {
            for span in &mut pair {
                span.style = span.style.patch(Style::new().bg(t.selection));
            }
        }
        spans.extend(pair);
    }
    frame.render_widget(Paragraph::new(Line::from(cut(spans, width))), rect);
}

// ---- status line ----

fn shift_short(id: &str) -> String {
    let bare = id.trim_start_matches("shift-");
    bare.chars().skip(bare.chars().count().saturating_sub(6)).collect()
}

/// One text field on the status row. A prefix, the text, and its cursor.
fn line_editor(frame: &mut Frame, rect: Rect, prefix: &str, text: &str, cursor: usize, t: &Theme) {
    if rect.width == 0 {
        return;
    }
    let width = rect.width as usize;
    let room = width.saturating_sub(prefix.width() + 1);
    // What fits before the cursor, dropping whole characters from the front.
    let mut start = cursor;
    let mut used = 0usize;
    for ch in text[..cursor].chars().rev() {
        let columns = ch.width().unwrap_or(0);
        if used + columns > room {
            break;
        }
        used += columns;
        start -= ch.len_utf8();
    }
    let after_room = width.saturating_sub(prefix.width() + used);
    let after: String = text[cursor..].chars().map(|ch| (ch, ch.width().unwrap_or(0))).scan(0usize, |used, (ch, columns)| {
        *used += columns;
        (*used <= after_room).then_some(ch)
    }).collect();
    let line = Line::from(vec![Span::styled(prefix.to_string(), fg(t.emphasis)), Span::styled(text[start..cursor].to_string(), fg(t.text)), Span::styled(after, fg(t.text))]);
    frame.render_widget(Paragraph::new(line), rect);
    let col = used.min(width - 1) as u16;
    frame.set_cursor_position((rect.x + col, rect.y));
}

pub(crate) fn status(frame: &mut Frame, rect: Rect, boss: &Boss, live: &Live, t: &Theme) {
    if rect.width == 0 {
        return;
    }
    // A key being typed owns the row, and it is never echoed.
    if let Some(entry) = &boss.settings_edit {
        return crate::popups::hidden_editor(frame, rect, &entry.name, t);
    }
    if let Some(note) = &boss.note {
        return line_editor(frame, rect, "note ", &note.text, note.cursor, t);
    }
    // A prompt owns the row while it is open.
    if let Some(prompt) = &boss.prompt {
        return line_editor(frame, rect, "/", &prompt.text, prompt.cursor, t);
    }
    if let Some(picker) = &boss.picker {
        return line_editor(frame, rect, &format!("{}  ", picker.title()), &picker.buffer.text, picker.buffer.cursor, t);
    }
    if boss.mode == Mode::Command {
        return line_editor(frame, rect, ":", &boss.command.text, boss.command.cursor, t);
    }
    let (mode_fg, mode_bg) = match boss.mode {
        Mode::Normal => (t.mode_normal_fg, t.mode_normal_bg),
        Mode::Insert => (t.mode_insert_fg, t.mode_insert_bg),
        Mode::Command => (t.mode_command_fg, t.mode_command_bg),
    };
    let mut left = vec![
        Span::styled(format!(" {} ", boss.mode.word()), Style::new().fg(mode_fg).bg(mode_bg)),
        Span::styled(format!(" {} ", shift_short(&live.shift)), fg(t.dim)),
    ];
    if let Some(thread) = live.threads.get(boss.cursor) {
        left.push(Span::styled(format!(" {} ", clip(&thread.name, 16)), fg(t.emphasis)));
        if !thread.model.is_empty() {
            left.push(Span::styled(format!(" {} {} ", thread.model, thread.effort), fg(t.dim)));
        }
        if thread.context > 0 {
            left.push(Span::styled(format!(" ctx {} ", count(thread.context)), fg(t.dim)));
        }
    }
    let total = live.total();
    if !total.is_zero() {
        left.push(Span::styled(format!(" {total} "), fg(t.emphasis)));
    }
    let mut right = Vec::new();
    if !live.tray.is_empty() {
        right.push(Span::styled(format!(" {} waiting ", live.tray.len()), fg(t.warn).add_modifier(Modifier::BOLD)));
    }
    if let Some(proposal) = &live.proposal {
        right.push(Span::styled(format!(" order waiting {} ", money(sweatshop_core::event::Charge::credits(proposal.card.credits))), fg(t.warn).add_modifier(Modifier::BOLD)));
    }
    if live.proposal.is_none() && live.intake.as_ref().is_some_and(|intake| !intake.open().is_empty()) {
        right.push(Span::styled(" questions ", fg(t.warn).add_modifier(Modifier::BOLD)));
    }
    let unresolved = live.unresolved_questions().count();
    if unresolved > 0 {
        right.push(Span::styled(format!(" {unresolved} worker questions "), fg(t.ask).add_modifier(Modifier::BOLD)));
    }
    if let Some(plan) = live.plan.as_ref().filter(|plan| plan.status == sweatshop_core::workorder::Status::Running) {
        let counts = plan.counts();
        let done = counts[4] + counts[7];
        right.push(Span::styled(format!(" order {} of {} ", done, plan.order.units.len()), fg(t.running)));
    }
    if let Some(goal) = &live.goal {
        right.push(Span::styled(format!(" goal {} round {} ", goal.status.word(), goal.round), fg(t.emphasis)));
    }
    if boss.frozen.is_some() {
        right.push(Span::styled(" frozen ", fg(t.warn)));
    }
    if !boss.follow && boss.view == View::Desk {
        right.push(Span::styled(" more above ", fg(t.warn)));
    }
    let used: usize = left.iter().chain(&right).map(|span| span.width()).sum();
    if used < rect.width as usize {
        left.push(Span::raw(" ".repeat(rect.width as usize - used)));
    }
    left.extend(right);
    frame.render_widget(Paragraph::new(Line::from(cut(left, rect.width as usize))), rect);
}

// ---- what floats over the transcript ----

/// `rect` is the transcript and `room` is the whole body above the composer.
/// Everything here stays inside one of the two. The composer is never touched.
fn overlays(frame: &mut Frame, rect: Rect, room: Rect, boss: &Boss, live: &Live, t: &Theme, now: Instant) {
    if rect.width < 10 || rect.height < 3 {
        return;
    }
    // Everything here is clipped to the transcript. The composer is never touched.
    if boss.mode == Mode::Command {
        if let Some(spans) = completions(boss, t) {
            hint_strip(frame, rect, spans, t);
        }
    }
    if !boss.hints.is_empty() {
        let pending = boss.pending.iter().map(|key| key.show()).collect::<Vec<_>>().join(" ");
        let mut spans = vec![Span::styled(format!(" {pending}  "), fg(t.emphasis))];
        for (key, desc) in &boss.hints {
            spans.push(Span::styled(key.clone(), fg(t.boss)));
            spans.push(Span::styled(format!(" {desc}   "), fg(t.dim)));
        }
        hint_strip(frame, rect, spans, t);
    }
    if let Some((text, since)) = &live.notice {
        let lines: Vec<&str> = text.lines().collect();
        let stay = NOTICE_MS.max(lines.len() as u64 * 1200);
        if now.saturating_duration_since(*since) < Duration::from_millis(stay) {
            notice(frame, rect, &lines, t);
        }
    }
    if boss.tray_open {
        tray(frame, rect, boss, live, t);
    }
    if boss.picker.is_some() {
        picker(frame, rect, boss, t);
    }
    // The sheet pages, so it takes the whole body. The floor waits underneath.
    if boss.sheet_open {
        sheet_popup(frame, room, boss, t);
    }
    // Each of these opened on a key. None of them reaches the composer.
    if boss.order_open {
        crate::popups::order(frame, room, boss, live, t);
    }
    if boss.clarity_open {
        crate::popups::clarity(frame, room, boss, live, t);
    }
    if boss.questions_open {
        crate::popups::worker_questions(frame, room, boss, live, t);
    }
    if boss.settings_open {
        crate::popups::settings(frame, room, boss, live, t);
    }
}

/// One row at the bottom of the transcript, in its own background.
fn hint_strip(frame: &mut Frame, rect: Rect, spans: Vec<Span<'static>>, t: &Theme) {
    let area = Rect::new(rect.x, rect.bottom().saturating_sub(1), rect.width, 1);
    frame.render_widget(Panel::new().style(Style::new().bg(t.selection).fg(t.text)), area);
    frame.render_widget(Paragraph::new(Line::from(cut(spans, area.width.saturating_sub(1) as usize))), area);
}

/// What the command does once it is chosen, and what Tab could finish before.
fn completions(boss: &Boss, t: &Theme) -> Option<Vec<Span<'static>>> {
    let typed = boss.command.text.trim_start_matches(':');
    let (name, argued) = typed.split_once(' ').map(|(name, _)| (name, true)).unwrap_or((typed, false));
    let commands = crate::model::COMMANDS;
    if argued || commands.iter().any(|(command, _)| *command == name) {
        return commands.iter().find(|(command, _)| *command == name).map(|(command, desc)| {
            vec![Span::styled(format!(":{command}  "), fg(t.emphasis)), Span::styled(desc.to_string(), fg(t.text))]
        });
    }
    let candidates: Vec<&str> = commands.iter().map(|(command, _)| *command).filter(|command| command.starts_with(name)).collect();
    if !(2..=8).contains(&candidates.len()) {
        return None;
    }
    let mut spans = vec![Span::styled(" Tab  ", fg(t.emphasis))];
    for candidate in candidates {
        spans.push(Span::styled(format!("{candidate}   "), fg(t.text)));
    }
    Some(spans)
}

fn notice(frame: &mut Frame, rect: Rect, lines: &[&str], t: &Theme) {
    let width = lines.iter().map(|line| line.width()).max().unwrap_or(0) as u16 + 4;
    let area = boxed(frame, rect, (width, lines.len() as u16 + 2), t, Line::from(""), None);
    let inner = inside(area);
    let rows: Vec<Line<'static>> = lines.iter().enumerate().map(|(index, line)| Line::styled(clip(line, inner.width as usize), fg(if index == 0 { t.emphasis } else { t.text }))).collect();
    frame.render_widget(Paragraph::new(Text::from(rows)), inner);
}

/// Sign-offs wait here until the boss comes. They never open by themselves.
fn tray(frame: &mut Frame, rect: Rect, boss: &Boss, live: &Live, t: &Theme) {
    let width = rect.width.saturating_sub(6).clamp(24, 72);
    let detail_width = width.saturating_sub(4).max(12) as usize;
    let items: Vec<Vec<Line<'static>>> = live
        .tray
        .iter()
        .map(|item| {
            let mut lines = vec![Line::from(vec![
                Span::styled(clip(&item.agent.0, 14), fg(t.dim)),
                Span::styled(format!("  {}", clip(&item.title, detail_width.saturating_sub(18))), fg(t.emphasis)),
            ])];
            lines.extend(wrap(&clean(&item.detail), fg(t.text), detail_width, "", "").lines.into_iter().take(3));
            lines
        })
        .collect();
    // The popup keeps a border on every side of the transcript.
    let room = rect.height.saturating_sub(4).max(3) as usize;
    // Start where the selected item still fits, then fill the rest.
    let mut first = boss.tray_cursor.min(items.len().saturating_sub(1));
    let mut used = items.get(first).map_or(0, |item| item.len());
    while first > 0 && used + items[first - 1].len() <= room {
        first -= 1;
        used += items[first].len();
    }
    let mut lines = Vec::new();
    let mut taken = 0usize;
    for (index, item) in items.iter().enumerate().skip(first) {
        if index > boss.tray_cursor && taken + item.len() > room {
            break;
        }
        for (row, line) in item.iter().enumerate() {
            let selected = index == boss.tray_cursor;
            let mut line = line.clone();
            line.spans.insert(0, Span::styled("  ", if selected { Style::new().bg(t.emphasis) } else { Style::default() }));
            if selected && row == 0 {
                for span in &mut line.spans[1..] {
                    span.style = span.style.patch(Style::new().bg(t.selection));
                }
                line = pad(line, width.saturating_sub(2) as usize, Style::new().bg(t.selection));
            }
            lines.push(line);
        }
        taken += item.len();
    }
    let footer = format!(
        " {} approve   {} deny   {} all   {} close ",
        keys(&boss.keymap, Section::Tray, Action::Approve),
        keys(&boss.keymap, Section::Tray, Action::Deny),
        keys(&boss.keymap, Section::Tray, Action::ApproveAll),
        keys(&boss.keymap, Section::Tray, Action::Close)
    );
    let area = boxed(
        frame,
        rect,
        (width, lines.len() as u16 + 2),
        t,
        Line::styled(format!(" sign-offs, {} waiting ", live.tray.len()), fg(t.heading)),
        Some(Line::styled(footer, fg(t.dim)).right_aligned()),
    );
    frame.render_widget(Paragraph::new(Text::from(lines)), inside(area));
}

fn picker(frame: &mut Frame, rect: Rect, boss: &Boss, t: &Theme) {
    let Some(picker) = &boss.picker else { return };
    let matches = fuzzy(&picker.buffer.text, &picker.items);
    let width = rect.width.saturating_sub(6).clamp(24, 64);
    let rows = rect.height.saturating_sub(4).clamp(3, 14) as usize;
    let top = window_top(picker.selected, matches.len(), rows);
    let query = picker.buffer.text.trim().to_lowercase();
    let mut lines = Vec::new();
    for (row, &index) in matches.iter().enumerate().skip(top).take(rows) {
        let (id, label) = &picker.items[index];
        let mut id_spans = vec![Span::styled(id.clone(), fg(t.text))];
        let mut label_spans = vec![Span::styled(clip(label, 40), fg(t.dim))];
        if !query.is_empty() {
            let hay = format!("{id} {label}").to_lowercase();
            if let Some((_, positions)) = matched_positions(&query, &hay) {
                // Only when lowercasing kept every length. Then a position says which half it is in.
                if hay.len() == id.len() + 1 + label.len() {
                    let (in_id, in_label): (Vec<usize>, Vec<usize>) = positions.into_iter().partition(|at| *at < id.len());
                    let hit = fg(t.boss).add_modifier(Modifier::BOLD);
                    id_spans = lit(id, &in_id, fg(t.text), hit);
                    label_spans = lit(label, &in_label.iter().map(|at| at - id.len() - 1).collect::<Vec<_>>(), fg(t.dim), hit);
                }
            }
        }
        let mut spans = vec![Span::raw(" "), Span::raw(" ")];
        spans.extend(id_spans);
        spans.push(Span::styled("   ", fg(t.dim)));
        spans.extend(label_spans);
        let mut line = Line::from(cut(spans, width.saturating_sub(2) as usize));
        if row == picker.selected {
            line = pad(line, width.saturating_sub(2) as usize, Style::new().bg(t.selection));
            if let Some(bar) = line.spans.first_mut() {
                bar.style = Style::new().bg(t.emphasis);
            }
        }
        lines.push(line);
    }
    let footer = " Enter picks   Esc cancels ";
    let area = boxed(
        frame,
        rect,
        (width, rows as u16 + 2),
        t,
        Line::styled(format!(" {} ", picker.title()), fg(t.heading)),
        Some(Line::styled(footer, fg(t.dim)).right_aligned()),
    );
    frame.render_widget(Paragraph::new(Text::from(lines)), inside(area));
}

/// The hotkeys or the commands, when no window could be opened. Columns side
/// by side, a page at a time.
fn sheet_popup(frame: &mut Frame, rect: Rect, boss: &Boss, t: &Theme) {
    let (title, text): (&str, String) = match boss.sheet {
        Sheet::Hotkeys => (" Sweaty Shop hotkeys ", cheatsheet(&boss.keymap)),
        Sheet::Commands => (" Commands ", commands_text()),
    };
    // The title already says what it is. The text starts at its first section.
    let lines: Vec<&str> = text.lines().skip(2).collect();
    let area = boxed(frame, rect, (rect.width, rect.height), t, Line::styled(title, fg(t.heading)), None);
    let inner = inside(area);
    if inner.width < 8 || inner.height < 2 {
        return;
    }
    const COLUMN: usize = 58;
    let columns = (inner.width as usize / COLUMN).max(1);
    // One row at the bottom says which page this is.
    let rows = inner.height.saturating_sub(1) as usize;
    let page_size = columns * rows;
    let pages = lines.len().div_ceil(page_size).max(1);
    let page = boss.sheet_page % pages;
    for column_at in 0..columns {
        for row in 0..rows {
            let index = page * page_size + column_at * rows + row;
            let Some(line) = lines.get(index) else { continue };
            let cell = Rect::new(inner.x + (column_at * COLUMN) as u16, inner.y + row as u16, COLUMN as u16, 1).intersection(inner);
            // A section title, a group, or a key. The indent says which.
            let style = if line.starts_with("    ") { fg(t.text) } else if line.starts_with("  ") { fg(t.emphasis) } else { fg(t.heading) };
            frame.render_widget(Paragraph::new(Line::styled(clip(line, cell.width as usize), style)), cell);
        }
    }
    let footer = Line::styled(format!(" page {} of {pages}   Space next   Esc close ", page + 1), fg(t.dim)).right_aligned();
    let strip = Rect::new(inner.x, inner.bottom().saturating_sub(1), inner.width, 1);
    frame.render_widget(Panel::new().style(Style::new().bg(t.selection).fg(t.text)), strip);
    frame.render_widget(Paragraph::new(footer), strip);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use sweatshop_core::Event;

    fn theme() -> Theme {
        Theme::load(&sweatshop_core::config::Paths::detect(), "solarized-light").unwrap()
    }

    fn model() -> Model {
        let dir = tempfile::tempdir().unwrap();
        let paths = sweatshop_core::config::Paths { config_dir: dir.path().to_path_buf(), ..sweatshop_core::config::Paths::detect() };
        let keymap = Keymap::load(&paths).unwrap();
        std::mem::forget(dir);
        let now = Instant::now();
        let mut live = Live { threads: vec![], questions: vec![], tray: Vec::new(), notice: None, info: Default::default(), shift: "shift-18f3a2b4c9d1e-03".into(), private: false, landed: None, intake: None, proposal: None, plan: None, goal: None };
        live.info.project = "demo".into();
        Model::new(keymap, live, now, "solarized-light", "solarized-dark")
    }

    /// What the screen says, one string per row, trailing spaces off.
    fn rows(terminal: &mut Terminal<TestBackend>) -> Vec<String> {
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area.height)
            .map(|y| {
                let row: String = (0..buffer.area.width).map(|x| buffer[(x, y)].symbol()).collect();
                row.trim_end().to_string()
            })
            .collect()
    }

    fn draw(model: &mut Model, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| desk(frame, model, &theme(), Instant::now())).unwrap();
        rows(&mut terminal)
    }

    /// The composer's top border and the status row. The composer is the last
    /// box on the screen and nothing sits below it but the status row.
    fn composer_and_status_are_intact(rows: &[String]) -> bool {
        let Some(top) = rows.iter().rposition(|row| row.starts_with('┌')) else { return false };
        let composer = &rows[top];
        let status = &rows[rows.len() - 1];
        let ok = composer.starts_with('┌') && composer.ends_with('┐') && (status.contains("NORMAL") || status.contains("INSERT"));
        assert!(ok, "rows {} composer {composer:?} status {status:?}", rows.len());
        ok
    }

    #[test]
    fn an_empty_desk_names_the_keys_and_keeps_the_composer_clear() {
        let mut model = model();
        let rows = draw(&mut model, 120, 24);
        assert!(rows[1].contains("Sweaty Shop"), "{rows:#?}");
        assert!(rows[2].contains("demo"), "{rows:#?}");
        assert!(rows[4].trim_start().starts_with("i ") && rows[4].contains("write a brief"), "the keys come from the keymap. {rows:#?}");
        assert!(rows.iter().any(|row| row.contains("<Enter>") && row.contains("send it. Esc leaves insert first")) && rows.iter().any(|row| row.contains("<Space> c") && row.contains("every agent live")), "{rows:#?}");
        assert!(rows[20].contains("nobody yet"), "{rows:#?}");
        assert!(composer_and_status_are_intact(&rows), "{rows:#?}");
    }

    #[test]
    fn a_stream_lands_in_the_transcript_and_never_moves_the_composer() {
        let mut model = model();
        model.boss.mode = Mode::Insert;
        model.boss.composer.insert("half typed");
        let now = Instant::now();
        for event in [
            Event::AgentStarted { agent: "c-001".into(), model: "glm-5.4".into(), effort: "high".into(), persona: 0.0 },
            Event::TextDelta { agent: "c-001".into(), text: "here comes a reply".into() },
            Event::Assistant { id: "a1".into(), agent: "c-001".into(), model: "glm-5.4".into(), reasoning: String::new(), text: "here comes a reply, whole".into(), tool_calls: vec![], usage: Default::default(), stop: Default::default() },
            Event::ToolResult { agent: "c-001".into(), call_id: "c".into(), tool: "read".into(), ok: false, summary: "src/lib.rs is gone".into() },
        ] {
            model.reduce(&event, now);
        }
        let rows = draw(&mut model, 120, 24);
        assert!(rows[0].contains("here comes a reply, whole"), "{rows:#?}");
        assert!(rows[2].contains("failed read") && rows[2].contains("src/lib.rs is gone"), "{rows:#?}");
        assert!(rows[21].contains("half typed"), "{rows:#?}");
        assert!(composer_and_status_are_intact(&rows), "{rows:#?}");
        assert_eq!(model.boss.composer.text, "half typed", "a stream never touches the draft");
        assert_eq!(rows[23].contains("INSERT"), true);
    }

    #[test]
    fn a_raised_question_shows_on_the_desk_and_the_floor_without_touching_the_boss() {
        let mut model = model();
        model.boss.mode = Mode::Insert;
        model.boss.composer.insert("half typed");
        let now = Instant::now();
        model.reduce(&Event::AgentStarted { agent: "c-001".into(), model: "glm-5.4".into(), effort: "high".into(), persona: 0.0 }, now);
        model.reduce(&Event::Question { id: "q1".into(), agent: "c-001".into(), ask: "Does the ledger count a rerun?".into(), default: "Yes, as its own line".into() }, now);
        let rows = draw(&mut model, 120, 24);
        assert!(rows.iter().any(|row| row.contains("asking") && row.contains("Does the ledger count a rerun?")), "the question. {rows:#?}");
        assert!(rows.iter().any(|row| row.contains("going with  Yes, as its own line")), "and the default it went on with. {rows:#?}");
        assert!(rows.iter().any(|row| row.contains("C-001") && row.contains("asking")), "the floor row carries the word. {rows:#?}");
        assert_eq!(model.boss.composer.text, "half typed", "a question never touches the draft");
        assert!(composer_and_status_are_intact(&rows), "{rows:#?}");
        assert!(rows[23].contains("INSERT"), "{rows:#?}");
    }

    #[test]
    fn a_question_knocks_twice_and_then_rests() {
        let t = theme();
        for name in ["solarized-light", "solarized-dark", "dracula"] {
            let theme = Theme::load(&sweatshop_core::config::Paths::detect(), name).unwrap();
            assert_eq!(state_word_color(AgentState::Asking, &theme), theme.ask);
            for other in [theme.warn, theme.error, theme.wait, theme.running] {
                assert_ne!(theme.ask, other, "{name}: a question is its own color, not one of the four already on the floor");
            }
        }
        assert_eq!(state_word_color(AgentState::Asking, &t), t.ask, "a question has a color of its own, beside the orange of needs you");
        assert_ne!(t.ask, t.warn);
        let start = *START.get_or_init(Instant::now);
        let at = |ms: u64| start + Duration::from_millis(ms);
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        assert!(near(knock(at(0), 2600), 0.0) && near(knock(at(182), 2600), 1.0) && near(knock(at(364), 2600), 0.0), "the first swell rises and closes");
        assert!(near(knock(at(910), 2600), 1.0), "the second lands at 0.35 of the period");
        assert!(knock(at(1_500), 2600) == 0.0 && knock(at(2_599), 2600) == 0.0, "then it rests, and the word sits still");
        // With motion off the word keeps its color and nothing moves.
        assert_eq!(state_color(AgentState::Asking, &t, at(182), true), t.ask);
        assert_ne!(state_color(AgentState::Asking, &t, at(182), false), t.ask, "and with it on, the swell is a change of color");
    }

    #[test]
    fn a_long_thread_scrolls_and_search_finds_what_is_off_screen() {
        let mut model = model();
        let now = Instant::now();
        model.reduce(&Event::AgentStarted { agent: "c-001".into(), model: "glm-5.4".into(), effort: "high".into(), persona: 0.0 }, now);
        for n in 0..40 {
            model.reduce(&Event::ToolResult { agent: "c-001".into(), call_id: format!("c{n}"), tool: "bash".into(), ok: true, summary: format!("step {n} of the long run") }, now);
        }
        let rows = draw(&mut model, 120, 24);
        assert!(rows[1].contains("step 30 of the long run") && rows[19].contains("step 39") && !rows.iter().any(|row| row.contains("step 29")), "the newest is on screen and the oldest is above. {rows:#?}");
        assert!(model.vp.total > 24, "{}", model.vp.total);

        model.boss.search = Some("step 7".into());
        model.boss.search_hit = 0;
        let rows = draw(&mut model, 120, 24);
        assert_eq!(model.vp.search_lines, vec![14], "one row holds it. {:?}", model.vp.search_lines);
        assert!(!rows.iter().any(|row| row.contains("step 7 ")), "the hit is off screen above. {rows:#?}");
        // The next key to it scrolls there.
        model.press(crate::keys::Input::Key(crate::keys::Key::Char('n')), now);
        let rows = draw(&mut model, 120, 24);
        assert!(rows.iter().any(|row| row.contains("step 7 ")), "{rows:#?}");
    }

    #[test]
    fn the_floor_is_a_gutter_wide_and_one_line_narrow() {
        let mut model = model();
        let now = Instant::now();
        model.live.threads.push(Thread::new("c-001".into(), "C-001", "glm-5.4", "high", now));
        model.live.threads[0].has_work = true;
        let rows = draw(&mut model, 120, 30);
        assert!(rows[0].contains("Shop Floor"), "{rows:#?}");
        assert!(rows.iter().any(|row| row.contains("C-001") && row.contains("idle")), "{rows:#?}");

        let rows = draw(&mut model, 80, 24);
        let floor = rows.iter().position(|row| row.contains("floor ")).expect("the strip");
        assert!(rows[floor].contains("C-001 idle"), "{rows:#?}");
        assert!(!rows.iter().any(|row| row.contains("Shop Floor")), "{rows:#?}");
        assert!(composer_and_status_are_intact(&rows), "{rows:#?}");
    }

    #[test]
    fn a_tray_stays_above_the_composer() {
        let mut model = model();
        let now = Instant::now();
        model.live.threads.push(Thread::new("c-001".into(), "C-001", "glm-5.4", "high", now));
        model.reduce(&Event::SignOff { id: "s1".into(), agent: "c-001".into(), tool: "bash".into(), title: "git push".into(), detail: "one-way door".into() }, now);
        assert!(!model.boss.tray_open, "a sign-off never opens the tray by itself");
        model.boss.tray_open = true;
        let rows = draw(&mut model, 120, 24);
        assert!(rows.iter().any(|row| row.contains("sign-offs, 1 waiting")), "{rows:#?}");
        assert!(rows.iter().any(|row| row.contains("git push")) && rows.iter().any(|row| row.contains("one-way door")), "{rows:#?}");
        assert!(rows.iter().any(|row| row.contains("y approve   n deny")), "the tray's keys come from the keymap. {rows:#?}");
        assert!(composer_and_status_are_intact(&rows), "{rows:#?}");
    }

    #[test]
    fn the_composer_grows_with_a_short_draft_and_stops_at_a_long_one() {
        let mut model = model();
        model.boss.composer.set("one\ntwo\nthree");
        let rows = draw(&mut model, 120, 24);
        assert!(rows.iter().any(|row| row.contains("│one")) && rows.iter().any(|row| row.contains("│two")) && rows.iter().any(|row| row.contains("│three")) && rows[23].contains("NORMAL"), "{rows:#?}");

        model.boss.composer.set(&("line\n".repeat(400)));
        let rows = draw(&mut model, 120, 24);
        // A third of a 24 row screen is 8 rows of draft, plus two borders.
        let top = rows.iter().rposition(|row| row.starts_with('┌')).unwrap();
        let bottom = rows.iter().rposition(|row| row.starts_with('└')).unwrap();
        assert!(bottom - top <= 8 + 1, "a giant draft gets a third of the screen and scrolls. {}", bottom - top + 1);
        assert!(rows[top + 1].contains("line"), "and the rows near the cursor are the ones shown. {:?}", rows[top + 1]);
        // Seven rows of text, then the empty row the cursor sits on.
        assert_eq!(rows.iter().filter(|row| row.contains("line")).count(), 7, "every row of the box but the cursor row is a draft row");
        assert!(composer_and_status_are_intact(&rows), "{rows:#?}");
    }

    #[test]
    fn helpers_cut_and_find_without_splitting_a_character() {
        assert_eq!(clip("日本語のテキスト", 7), "日本語", "a wide character that would cross the edge is left out");
        assert_eq!(clip("日本語のテキスト", 8), "日本語の");
        assert_eq!(cut(vec![Span::raw("abcdef".to_string()), Span::raw("ghij".to_string())], 8), vec![Span::raw("abcdef".to_string()), Span::raw("gh".to_string())]);
        assert_eq!(find_all("Rust rust RUSTx", "rust"), vec![0, 5, 10]);
        assert_eq!(find_all(" Straße straße ", "STRASSE"), Vec::<usize>::new(), "a sharp s is not two letters here");
        assert_eq!(find_all("École école", "école"), vec![0, 7], "byte offsets, and é is two bytes");
        assert!(contains("abc", ""));
        assert_eq!(count(12_345), "12.3k");
        assert_eq!(clock(Duration::from_secs(3725)), "1:02:05");
    }

    /// A waiting order with two units and one card.
    fn order() -> (sweatshop_core::planning::Proposal, sweatshop_core::workorder::Plan) {
        use sweatshop_core::workorder::{Ceiling, Check, Merge, Priced, Plan, Stage, Status, WorkOrder};
        use sweatshop_core::router::Pick;
        let units: Vec<sweatshop_core::workorder::Unit> = ["a", "b"]
            .into_iter()
            .map(|id| sweatshop_core::workorder::Unit {
                id: id.into(),
                title: format!("Write {id}.rs"),
                outcome: "It parses".into(),
                check: if id == "a" { Check::Command { argv: vec!["cargo".into(), "test".into()], cwd: ".".into() } } else { Check::Judge { criterion: "It reads well".into() } },
                files: vec![],
                depends_on: vec![],
                kind: "code".into(),
                size: sweatshop_core::workorder::Size::M,
                persona: 0.0,
                lead: "chuma".into(),
                polish: false,
                sensitive: false,
                context: Default::default(),
            })
            .collect();
        let order = WorkOrder { goal: "Ship the parser".into(), units, ceiling: Ceiling { credits: 30.0, usd: 0.0, turns: 72, minutes: 60 }, merge: Merge::Ask, risks: vec!["A cycle in the grammar".into()] };
        let lines: Vec<Priced> = order.units.iter().map(|unit| Priced { unit: unit.id.clone(), stage: Stage::Work, who: String::new(), pick: Pick { model: "glm-5.4".into(), effort: "high".into(), pass: 0.9, usage: Default::default(), charge: sweatshop_core::event::Charge::credits(7.5), flags: vec![] } }).collect();
        let mut plan = Plan::new(order, Status::Waiting);
        plan.price_from(&lines);
        let windows = vec![sweatshop_core::budget::Windows { provider: "zai".into(), five_hour: sweatshop_core::budget::Window { used: 0.0, quota: 12_000.0, frees: None }, weekly: None }];
        let proposal = sweatshop_core::planning::Proposal {
            brief: "Build a parser".into(),
            intake: sweatshop_core::planning::Intake { goal: "Ship the parser".into(), ..Default::default() },
            plan: plan.clone(),
            lines,
            card: sweatshop_core::budget::Card { credits: 15.0, usd: 0.0, per_model: vec![], windows, night_credits: 7.5, pauses: vec!["b".into()] },
        };
        (proposal, plan)
    }

    fn sheet(rows: &[String]) -> String {
        rows.join("\n")
    }

    #[test]
    fn a_waiting_order_shows_its_card_its_units_and_what_it_waits_on() {
        use sweatshop_core::event::Event;
        let mut model = model();
        let (proposal, _) = order();
        model.reduce(&Event::WorkOrder { json: serde_json::to_value(&proposal).unwrap() }, Instant::now());
        let rows = draw(&mut model, 120, 24);
        assert!(!sheet(&rows).contains("Work order, waiting"), "it never opens by itself");
        assert!(rows[23].contains("order waiting 15.000"), "the status line says something waits. {:?}", rows[23]);
        model.boss.order_open = true;
        let rows = draw(&mut model, 120, 24);
        let page = sheet(&rows);
        for needle in ["Work order, waiting on you", "Ship the parser", "Estimate   15.000 credits", "0.1% of 5 hours", "Night shift 7.500 credits", "Ceiling    30 credits, 72 turns, 60 minutes", "risk  A cycle in the grammar", "Waits for a window  b", "a", "Write a.rs", "glm-5.4", "7.500 credits", "cargo test", "It reads well"] {
            assert!(page.contains(needle), "{needle}. {page}");
        }
        assert!(page.contains("a approve") && page.contains("Esc close") && !rows[1].contains("││"), "the footer's keys come from the keymap, and the box has one right edge. {:?}", rows[1]);
        assert!(composer_and_status_are_intact(&rows), "{rows:#?}");
        // The cursor row is the whole row's background.
        assert!(model.boss.order_cursor == 0);
    }

    #[test]
    fn a_running_order_shows_who_is_on_what_and_how_far_along_it_is() {
        use sweatshop_core::workorder::{State, Status};
        let mut model = model();
        let (_, mut plan) = order();
        plan.status = Status::Running;
        plan.report = Some("Ship the parser\n\nmerged  a  Write a.rs\n".into());
        plan.progress[0].state = State::Merged;
        plan.progress[0].contractor = Some("c-002".into());
        plan.progress[0].model = Some("glm-5.4".into());
        plan.progress[0].effort = Some("high".into());
        plan.progress[0].spent = sweatshop_core::event::Charge::credits(6.25);
        plan.progress[0].cleared = vec![sweatshop_core::workorder::Stage::Work, sweatshop_core::workorder::Stage::Lead];
        plan.progress[1].state = State::Failed;
        plan.progress[1].note = Some("The check failed. Exit was not 0.\n3 tests failed".into());
        model.live.plan = Some(plan);
        model.boss.order_open = true;
        let rows = draw(&mut model, 120, 24);
        let page = sheet(&rows);
        for needle in ["Work order", "running", "spent of an estimated 15.000", "merge is ask", "Write a.rs", "C-002", "6.250 credits of 7.500 credits", "work ok", "Write b.rs", "check failed", "The check failed"] {
            assert!(page.contains(needle), "{needle}. {page}");
        }
        assert!(page.contains("m merge") && page.contains("start again"), "{page}");
        assert!(composer_and_status_are_intact(&rows), "{rows:#?}");
        model.boss.order_report = true;
        let rows = draw(&mut model, 120, 24);
        assert!(sheet(&rows).contains("Write a.rs") && sheet(&rows).contains("merged"), "the report replaces the units. {}", sheet(&rows));
    }

    #[test]
    fn the_clarity_gate_lists_each_question_with_its_default() {
        use sweatshop_core::event::Event;
        let mut model = model();
        let intake = sweatshop_core::planning::Intake {
            goal: "Ship the parser".into(),
            open_questions: vec![sweatshop_core::planning::Question { id: "q1".into(), ask: "Which grammar?".into(), default: "EBNF".into(), answer: None }, sweatshop_core::planning::Question { id: "q2".into(), ask: "Who reads it?".into(), default: "The CLI only".into(), answer: None }],
            ..Default::default()
        };
        model.reduce(&Event::Intake { json: serde_json::to_value(&intake).unwrap() }, Instant::now());
        assert!(draw(&mut model, 120, 24)[23].contains("questions"), "the status line says questions are open");
        model.boss.clarity_open = true;
        let rows = draw(&mut model, 120, 24);
        let page = sheet(&rows);
        for needle in ["Clarity gate", "Which grammar?", "default  EBNF", "Who reads it?", "a every default", "r answer in the draft"] {
            assert!(page.contains(needle), "{needle}. {page}");
        }
        assert!(composer_and_status_are_intact(&rows), "{rows:#?}");
    }

    #[test]
    fn the_settings_list_keys_and_never_show_one() {
        use sweatshop_core::secrets::Source;
        let mut model = model();
        model.live.info.keys = vec![
            crate::model::KeyRow { label: "DeepSeek API Platform".into(), env: "DEEPSEEK_API_KEY".into(), source: Source::File },
            crate::model::KeyRow { label: "Kimi".into(), env: "MOONSHOT_API_KEY".into(), source: Source::Missing },
        ];
        model.live.info.settings = vec![crate::model::SettingRow { key: "shop.max_parallel".into(), name: "max_parallel".into(), value: "4".into(), what: "contractors running at once".into() }];
        model.boss.settings_open = true;
        let rows = draw(&mut model, 120, 24);
        let page = sheet(&rows);
        for needle in ["Settings", "Keys", "DeepSeek API Platform", "DEEPSEEK_API_KEY", "set, in the key file", "MOONSHOT_API_KEY", "missing", "Shop", "max_parallel", "Enter change"] {
            assert!(page.contains(needle), "{needle}. {page}");
        }
        // A key being typed is stars on the status row and nowhere else.
        model.boss.settings_edit = Some(crate::model::EditBox { name: "DEEPSEEK_API_KEY".into(), key: true, buffer: crate::composer::Composer::load("sk-live-secret-42") });
        let rows = draw(&mut model, 120, 24);
        let page = sheet(&rows);
        assert!(!page.contains("sk-live") && !page.contains("secret-42"), "{page}");
        assert!(rows[23].contains("DEEPSEEK_API_KEY  ********"), "{:?}", rows[23]);
        assert!(page.contains("never shown, logged, or saved in a shift"), "{page}");
    }

    #[test]
    fn the_draft_window_keeps_the_cursor_inside() {
        let text = format!("{}
cursor here
{}", "a".repeat(5000), "b".repeat(5000));
        let cursor = text.find("cursor").unwrap() + 3;
        let (start, end) = window(&text, cursor, 6, 40);
        assert!(start <= cursor && cursor < end);
        assert!(text[start..].starts_with("cursor"), "a line starts the window. {:?}", &text[start..start + 10]);
        assert!(text[..end].ends_with("bbb"), "a giant next line is shown from its start, as far as the budget reaches. {:?}", &text[end - 10..end]);
        assert!(end - start < 1000, "{}", end - start);
        let (start, end) = window("short", 2, 6, 40);
        assert_eq!((start, end), (0, 5));
    }
}

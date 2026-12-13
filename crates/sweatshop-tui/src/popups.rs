//! Three popups over the body of the Desk. The work order, the clarity gate,
//! and the settings. Each opens on a key and never by itself, and none of them
//! ever reaches the composer. [shelf: sweaty-shop/manual/views-and-hotkeys]

use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block as Panel, Clear, Paragraph};
use ratatui::Frame;
use sweatshop_core::budget::Card;
use sweatshop_core::planning::Proposal;
use sweatshop_core::workorder::{Ceiling, Plan, Stage, State, Status};

use crate::keymap::{Action, Section};
use crate::model::{merge_word, Boss, Live};
use crate::theme::Theme;
use crate::views::{clean, clip, fg, inside, keys, money, pad};
use crate::wrap::wrap;
use unicode_width::UnicodeWidthStr;

/// One row of a popup, and the unit or item it belongs to.
type Row = (Line<'static>, Option<usize>);

/// A bordered box over exactly `room`. Nothing of what is underneath survives
/// at an edge, and the composer below it is never touched.
fn full_box(frame: &mut Frame, room: Rect, t: &Theme, top: Line<'static>, bottom: Option<Line<'static>>) -> Rect {
    if room.width < 8 || room.height < 3 {
        return Rect::new(0, 0, 0, 0);
    }
    frame.render_widget(Clear, room);
    frame.render_widget(Panel::bordered().border_style(fg(t.border)).style(Style::new().bg(t.bg).fg(t.text)).title_top(top).title_bottom(bottom.unwrap_or_default()), room);
    room
}

/// An API key being typed. It is never echoed, not even as dots per character.
pub fn hidden_editor(frame: &mut Frame, rect: Rect, name: &str, t: &Theme) {
    if rect.width == 0 {
        return;
    }
    let width = rect.width as usize;
    let stars = 8usize.min(width.saturating_sub(name.width() + 2));
    let line = Line::from(vec![Span::styled(format!("{name}  "), fg(t.emphasis)), Span::styled("*".repeat(stars), fg(t.text))]);
    frame.render_widget(Paragraph::new(line), rect);
    frame.set_cursor_position((rect.x + (name.width() + 2 + stars).min(width - 1) as u16, rect.y));
}

// ---- the work order ----

pub fn order(frame: &mut Frame, room: Rect, boss: &Boss, live: &Live, t: &Theme) {
    if live.proposal.is_none() && live.plan.is_none() {
        return;
    }
    let key = |action| keys(&boss.keymap, Section::Workorder, action);
    let waiting = live.proposal.is_some();
    let title = if waiting { " Work order, waiting on you " } else { " Work order " };
    let footer = if waiting {
        format!(" {} trim   {} approve   {} send back   j k unit   Esc close ", key(Action::ToggleUnit), key(Action::Approve), key(Action::Reject))
    } else {
        format!(" {} merge   {} start again   {} report   Esc close ", key(Action::MergeUnit), key(Action::ResumeSwarm), key(Action::ToggleReport))
    };
    let area = full_box(frame, room, t, Line::styled(title, fg(t.heading)), Some(Line::styled(footer, fg(t.dim)).right_aligned()));
    let inner = inside(area);
    if inner.width < 8 || inner.height < 2 {
        return;
    }
    let width = inner.width as usize;
    let report = live.plan.as_ref().is_some_and(|plan| boss.order_report && plan.report.is_some());
    if let Some(proposal) = live.proposal.as_ref().filter(|_| waiting) {
        let rows = proposal_rows(proposal, boss, width, t);
        let count = proposal.plan.order.units.len();
        return render(frame, inner, &rows, boss.order_cursor.min(count.saturating_sub(1)), t);
    }
    let plan = live.plan.as_ref().expect("checked above");
    if report {
        let rows: Vec<Row> = wrap(&clean(plan.report.as_deref().unwrap_or_default()), fg(t.text), width, "  ", "  ").lines.into_iter().map(|line| (line, None)).collect();
        let total = rows.len();
        let height = inner.height as usize;
        let top = boss.order_cursor.min(total.saturating_sub(height));
        for (row, (line, _)) in rows.iter().enumerate().skip(top).take(height) {
            frame.render_widget(Paragraph::new(line.clone()), Rect::new(inner.x, inner.y + (row - top) as u16, inner.width, 1));
        }
        return;
    }
    let rows = plan_rows(plan, width, t);
    render(frame, inner, &rows, boss.order_cursor.min(plan.order.units.len().saturating_sub(1)), t)
}

/// A cell of a column. Padded to its width, and never past it.
fn column(text: &str, width: usize) -> String {
    format!("{:<width$}", clip(text, width))
}

/// Text wrapped to the popup, on the rows it takes.
fn text(source: &str, width: usize, style: Style, first: &str, rest: &str) -> Vec<Line<'static>> {
    wrap(&clean(source), style, width, first, rest).lines
}

/// The Budget Card. What it costs, against which window, and where it stops.
fn card(card: &Card, ceiling: &Ceiling, t: &Theme) -> Vec<Line<'static>> {
    let mut out = vec![Line::styled(format!("Estimate   {:.3} credits", card.credits), fg(t.emphasis))];
    if card.usd > 0.0 {
        out.push(Line::styled(format!("           and ${:.4} on pay as you go", card.usd), fg(t.emphasis)));
    }
    for windows in &card.windows {
        let freed = windows.five_hour.frees.map(|at| format!(", frees {}", local(at))).unwrap_or_default();
        out.push(Line::from(vec![
            Span::styled("Windows    ", fg(t.dim)),
            Span::styled(format!("{:<5} {:>5.1}% of 5 hours{}", windows.provider, windows.five_hour.percent(card.credits), freed), fg(t.text)),
        ]));
        if let Some(weekly) = &windows.weekly {
            let freed = weekly.frees.map(|at| format!(", frees {}", local(at))).unwrap_or_default();
            out.push(Line::from(vec![
                Span::styled("           ", fg(t.dim)),
                Span::styled(format!("{:<5} {:>5.1}% of the week{}", "", weekly.percent(card.credits), freed), fg(t.text)),
            ]));
        }
    }
    out.push(Line::from(vec![
        Span::styled("Night shift ", fg(t.dim)),
        Span::styled(format!("{:.3} credits", card.night_credits), fg(t.text)),
    ]));
    for model in &card.per_model {
        let paid = if model.usd > 0.0 { format!("  and ${:.4}", model.usd) } else { String::new() };
        out.push(Line::from(vec![
            Span::styled("  ", fg(t.dim)),
            Span::styled(format!("{:<18}", model.model), fg(t.text)),
            Span::styled(format!("{:>8.3} credits{paid}", model.credits), fg(t.text)),
        ]));
    }
    out.push(Line::from(vec![
        Span::styled("Ceiling    ", fg(t.dim)),
        Span::styled(format!("{} credits, {} turns, {} minutes", short(ceiling.credits), ceiling.turns, ceiling.minutes), fg(t.text)),
    ]));
    if !card.pauses.is_empty() {
        let names: Vec<String> = card.pauses.iter().take(5).cloned().collect();
        let more = card.pauses.len().saturating_sub(5);
        out.push(Line::styled(format!("Waits for a window  {}{}", names.join(", "), if more > 0 { format!(", and {more} more") } else { String::new() }), fg(t.warn)));
    }
    out
}

/// A number the way a person reads it. 18.5, not 18.500.
fn short(n: f64) -> String {
    let text = format!("{n:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn local(at: chrono::DateTime<chrono::Utc>) -> String {
    at.with_timezone(&chrono::Local).format("%H:%M").to_string()
}

fn proposal_rows(proposal: &Proposal, boss: &Boss, width: usize, t: &Theme) -> Vec<Row> {
    let plan = &proposal.plan;
    let mut rows: Vec<Row> = Vec::new();
    rows.extend(text(&plan.order.goal, width, fg(t.emphasis), "  ", "  ").into_iter().map(|line| (line, None)));
    rows.push((Line::from(""), None));
    rows.extend(card(&proposal.card, &plan.order.ceiling, t).into_iter().map(|line| (line, None)));
    for risk in &plan.order.risks {
        rows.push((Line::from(vec![Span::styled("  risk  ", fg(t.warn)), Span::styled(clip(risk, width.saturating_sub(9)), fg(t.text))]), None));
    }
    rows.push((Line::from(""), None));
    for (index, unit) in plan.order.units.iter().enumerate() {
        let out = boss.order_out.iter().any(|id| *id == unit.id);
        let tone = if out { t.dim } else { t.text };
        let work = proposal.lines.iter().find(|line| line.unit == unit.id && line.stage == Stage::Work);
        let model = work.map_or(String::new(), |line| line.pick.model.clone());
        let effort = work.map_or(String::new(), |line| line.pick.effort.clone());
        rows.push((
            Line::from(vec![
                Span::styled(format!("{:<14}", unit.id), fg(if out { t.dim } else { t.emphasis })),
                Span::styled(clip(&unit.title, width.saturating_sub(24)), fg(tone)),
                Span::styled(String::from("  "), fg(tone)),
                Span::styled(money(plan.estimate(&unit.id, &proposal.lines)), fg(tone)),
                Span::styled(if out { "  out" } else { "" }, fg(t.warn)),
            ]),
            Some(index),
        ));
        rows.push((
            Line::from(vec![
                Span::styled("    ", fg(t.dim)),
                Span::styled(format!("{:<10} {:<16} {:<5}", unit.kind, model, effort), fg(tone)),
                Span::styled(clip(&unit.check.text(), width.saturating_sub(40)), fg(if unit.check.is_judge() { t.warn } else { t.tool })),
            ]),
            Some(index),
        ));
    }
    rows
}

fn state_tone(state: State, t: &Theme) -> Color {
    match state {
        State::Merged | State::Accepted => t.ok,
        State::Failed | State::Stopped => t.error,
        State::Running => t.running,
        State::Review => t.wait,
        State::Reopened => t.warn,
        State::Pending | State::Skipped => t.dim,
    }
}

fn status_word(status: Status) -> &'static str {
    match status {
        Status::Running => "running",
        Status::Done => "done",
        Status::Stopped => "stopped",
        Status::Approved => "starting",
        Status::Waiting => "waiting",
        Status::Draft => "draft",
    }
}

fn plan_rows(plan: &Plan, width: usize, t: &Theme) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    rows.extend(text(&plan.order.goal, width, fg(t.emphasis), "  ", "  ").into_iter().map(|line| (line, None)));
    rows.push((Line::from(vec![
        Span::styled(format!("  {}   ", status_word(plan.status)), fg(if plan.status == Status::Running { t.running } else { t.emphasis })),
        Span::styled(format!("{} spent of an estimated {}   {} model turns", plan.spent(), plan.estimated, plan.turns()), fg(t.text)),
    ]), None));
    rows.push((Line::from(vec![
        Span::styled("  ", fg(t.bg)),
        Span::styled(format!("ceiling {} credits, {} turns, {} minutes   {}", short(plan.order.ceiling.credits), plan.order.ceiling.turns, plan.order.ceiling.minutes, merge_word(plan.order.merge)), fg(t.dim)),
    ]), None));
    rows.push((Line::from(""), None));
    for (index, (unit, progress)) in plan.order.units.iter().zip(&plan.progress).enumerate() {
        rows.push((Line::from(vec![
            Span::styled(format!("{:<14}", unit.id), fg(t.emphasis)),
            Span::styled(clip(&unit.title, width.saturating_sub(34)), fg(t.text)),
            Span::styled(String::from("  "), fg(t.text)),
            Span::styled(progress.state.word(), fg(state_tone(progress.state, t))),
        ]), None));
        let badge = progress.contractor.as_deref().map(str::to_uppercase).unwrap_or_default();
        let again = if progress.attempts > 1 { format!("   try {}", progress.attempts) } else { String::new() };
        rows.push((Line::from(vec![
            Span::styled("    ", fg(t.dim)),
            Span::styled(format!("{:<6} {:<16} {:<5}", badge, progress.model.as_deref().unwrap_or("-"), progress.effort.as_deref().unwrap_or("")), fg(t.dim)),
            Span::styled(format!("{} of {}{again}", progress.spent, progress.estimate.unwrap_or_default()), fg(t.text)),
        ]), Some(index)));
        let mut gates = vec![Span::styled("    gates  ", fg(t.dim))];
        for (stage, wanted) in [(Stage::Work, true), (Stage::Lead, true), (Stage::Polish, unit.polish), (Stage::Audit, unit.sensitive)] {
            if !wanted {
                continue;
            }
            let passed = progress.cleared.contains(&stage);
            gates.push(Span::styled(format!("{}{}  ", stage.word(), if passed { " ok" } else { "" }), fg(if passed { t.ok } else { t.dim })));
        }
        gates.push(Span::styled(clip(&unit.check.text(), width.saturating_sub(48)), fg(if unit.check.is_judge() { t.warn } else { t.tool })));
        rows.push((Line::from(gates), Some(index)));
        if let Some(note) = progress.note.as_deref().and_then(|note| note.lines().next()) {
            rows.push((Line::from(vec![Span::styled("    ", fg(t.dim)), Span::styled(clip(note, width.saturating_sub(6)), fg(t.dim))]), Some(index)));
        }
    }
    rows
}

/// Show the rows around the selected item. The whole item stays on screen.
fn render(frame: &mut Frame, inner: Rect, rows: &[Row], cursor: usize, t: &Theme) {
    let height = inner.height as usize;
    let total = rows.len();
    let first = rows.iter().position(|(_, item)| *item == Some(cursor)).unwrap_or(0);
    let block = rows.iter().filter(|(_, item)| *item == Some(cursor)).count().max(1);
    let top = if first + block <= height { 0 } else { first + block - height }.min(total.saturating_sub(height));
    let selection = Style::new().bg(t.selection);
    for (row, (line, item)) in rows.iter().enumerate().skip(top).take(height) {
        let mut line = line.clone();
        if *item == Some(cursor) {
            for span in &mut line.spans {
                span.style = span.style.patch(selection);
            }
            line = pad(line, inner.width as usize, selection);
        }
        frame.render_widget(Paragraph::new(line), Rect::new(inner.x, inner.y + (row - top) as u16, inner.width, 1));
    }
}

// ---- the clarity gate ----

pub fn clarity(frame: &mut Frame, room: Rect, boss: &Boss, live: &Live, t: &Theme) {
    let Some(intake) = &live.intake else { return };
    let key = |action| keys(&boss.keymap, Section::Clarity, action);
    let footer = format!(" {} every default   {} answer in the draft   j k question   Esc close ", key(Action::AcceptDefaults), key(Action::Reply));
    let area = full_box(frame, room, t, Line::styled(" Clarity gate ", fg(t.heading)), Some(Line::styled(footer, fg(t.dim)).right_aligned()));
    let inner = inside(area);
    if inner.width < 8 || inner.height < 2 {
        return;
    }
    let width = inner.width as usize;
    let mut rows: Vec<Row> = Vec::new();
    rows.extend(text(&intake.goal, width, fg(t.emphasis), "  ", "  ").into_iter().map(|line| (line, None)));
    rows.push((Line::from(""), None));
    for (index, question) in intake.open().into_iter().enumerate() {
        rows.extend(text(&question.ask, width, fg(t.text), &format!("{}  ", question.id), "    ").into_iter().map(|line| (line, Some(index))));
        rows.extend(text(&format!("default  {}", question.default), width, fg(t.dim), "    ", "    ").into_iter().map(|line| (line, Some(index))));
    }
    render(frame, inner, &rows, boss.clarity_cursor.min(intake.open().len().saturating_sub(1)), t);
}

pub fn worker_questions(frame: &mut Frame, room: Rect, boss: &Boss, live: &Live, t: &Theme) {
    let open: Vec<_> = live.unresolved_questions().collect();
    let key = |action| keys(&boss.keymap, Section::Clarity, action);
    let footer = format!(" {} take default   {} write answer   j k question   Esc close ", key(Action::AcceptDefaults), key(Action::Reply));
    let title = format!(" Worker questions, {} unresolved ", open.len());
    let area = full_box(frame, room, t, Line::styled(title, fg(t.heading)), Some(Line::styled(footer, fg(t.dim)).right_aligned()));
    let inner = inside(area);
    if inner.width < 8 || inner.height < 2 {
        return;
    }
    let width = inner.width as usize;
    let mut rows = Vec::new();
    rows.extend(text("Answers apply to later runs and debriefs. Active workers keep their stated defaults.", width, fg(t.dim), "  ", "  ").into_iter().map(|line| (line, None)));
    rows.push((Line::from(""), None));
    for (index, question) in open.iter().enumerate() {
        rows.extend(text(&question.ask, width, fg(t.text), &format!("{}  ", question.id), "    ").into_iter().map(|line| (line, Some(index))));
        rows.extend(text(&format!("default  {}", question.default), width, fg(t.dim), "    ", "    ").into_iter().map(|line| (line, Some(index))));
    }
    if let Some((id, buffer)) = &boss.question_answer {
        rows.extend(text(&format!("Answer {id}. Enter saves; Esc cancels. {}", buffer.text), width, fg(t.ask), "  ", "  ").into_iter().map(|line| (line, None)));
    }
    render(frame, inner, &rows, boss.questions_cursor.min(open.len().saturating_sub(1)), t);
}

// ---- the settings ----

pub fn settings(frame: &mut Frame, room: Rect, boss: &Boss, live: &Live, t: &Theme) {
    let title = if boss.settings_edit.is_some() { " Settings. Enter saves, Esc cancels " } else { " Settings " };
    let area = full_box(frame, room, t, Line::styled(title, fg(t.heading)), Some(Line::styled(" Enter change   j k move   Esc close ", fg(t.dim)).right_aligned()));
    let inner = inside(area);
    if inner.width < 8 || inner.height < 2 {
        return;
    }
    let width = inner.width as usize;
    let mut rows: Vec<Row> = Vec::new();
    if let Some(entry) = &boss.settings_edit {
        let words = if entry.key {
            "Paste the key, then Enter. It is written to the key file, and it is never shown, logged, or saved in a shift.".to_string()
        } else {
            format!("{}. Enter saves it to your shop.toml. It takes effect at once.", entry.name)
        };
        rows.extend(text(&words, width, fg(t.warn), "  ", "  ").into_iter().map(|line| (line, None)));
    }
    rows.push((Line::styled("Keys", fg(t.heading)), None));
    // The longest environment name sets its column, so no name is cut and no row crowds the next.
    // Two columns of air after the longest of each, so no row touches the one beside it.
    let env = (live.info.keys.iter().map(|row| row.env.width()).max().unwrap_or(0) + 2).clamp(20, 36);
    let label = (live.info.keys.iter().map(|row| row.label.width()).max().unwrap_or(0) + 2).min(width.saturating_sub(env + 14));
    for (index, row) in live.info.keys.iter().enumerate() {
        rows.push((
            Line::from(vec![
                Span::styled("  ", fg(t.text)),
                Span::styled(column(&row.label, label), fg(t.text)),
                Span::styled(column(&row.env, env), fg(t.dim)),
                Span::styled(row.source.word(), fg(if row.source.is_set() { t.ok } else { t.warn })),
            ]),
            Some(index),
        ));
    }
    rows.push((Line::from(""), None));
    rows.push((Line::styled("Shop", fg(t.heading)), None));
    let keys = live.info.keys.len();
    for (index, row) in live.info.settings.iter().enumerate() {
        rows.push((
            Line::from(vec![
                Span::styled("  ", fg(t.text)),
                Span::styled(column(&row.name, 22), fg(t.text)),
                Span::styled(column(&row.value, 12), fg(t.emphasis)),
                Span::styled(clip(&row.what, width.saturating_sub(38)), fg(t.dim)),
            ]),
            Some(keys + index),
        ));
    }
    let count = keys + live.info.settings.len();
    let cursor = boss.settings_cursor.min(count.saturating_sub(1));
    // The row under the cursor explains itself, whole, under the list.
    let notes = if inner.height < 8 { 0 } else { 3 };
    render(frame, Rect::new(inner.x, inner.y, inner.width, inner.height - notes), &rows, cursor, t);
    if notes == 0 {
        return;
    }
    let said = match live.info.keys.get(cursor) {
        Some(row) => format!("{} is {}. {}", row.env, row.source.word(), row.label),
        None => live.info.settings.get(cursor.saturating_sub(keys)).map_or(String::new(), |row| row.what.clone()),
    };
    let room = Rect::new(inner.x, inner.y + inner.height - notes, inner.width, notes);
    for (n, line) in text(&said, width, fg(t.dim), "  ", "  ").into_iter().take(notes as usize).enumerate() {
        frame.render_widget(line, Rect::new(room.x, room.y + n as u16, room.width, 1));
    }
}

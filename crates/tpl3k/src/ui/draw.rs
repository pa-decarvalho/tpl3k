//! The screen's drawing, in the year 3000 theme of the README's banner (`docs/assets/draw.py`).

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Cell, Clear, Padding, Paragraph, Row, Table, Tabs, Wrap,
};
use ratatui_textarea::{DataCursor, TextArea};
use tpl3k_core::model::{Palette, Question, QuestionType, Rgb};

use super::state::{Field, Focus, Form, Mode, Screen, plain};
use super::{Context, Page};

const BG: Color = Color::Rgb(0x14, 0x14, 0x1c);
const POPUP: Color = Color::Rgb(0x12, 0x0a, 0x2c);
const CHROME: Color = Color::Rgb(0xee, 0xf1, 0xf6);
const SILVER: Color = Color::Rgb(0xc9, 0xce, 0xd6);
const DIM: Color = Color::Rgb(0x8a, 0x90, 0xa0);
const TEAL: Color = Color::Rgb(0x22, 0xd3, 0xc5);
const YELLOW: Color = Color::Rgb(0xff, 0xd2, 0x3f);
const ORANGE: Color = Color::Rgb(0xff, 0x7a, 0x1a);
const PINK: Color = Color::Rgb(0xff, 0x3d, 0x8b);
const RED: Color = Color::Rgb(0xff, 0x55, 0x55);
const VIOLET: Color = Color::Rgb(0x2b, 0x10, 0x55);

const CANCEL: &str = " [ Cancel ] ";
const GENERATE: &str = " Generate ▶ ";
const DONE: &str = " Done ▶ ";
/// Beside another title: what asks, and its version when the title has two lines.
const MARK: [&str; 2] = [" tpl3k ", concat!(" ", env!("CARGO_PKG_VERSION"), " ")];

pub fn draw(frame: &mut Frame, at: &Context, pages: &[Page], screen: &mut Screen) {
    frame.render_widget(Block::new().style(Style::new().bg(BG)), frame.area());
    let page = &pages[screen.forms[screen.tab].0];
    let area = frame.area();
    // The logo, else the title on one line; a short terminal keeps its rows for the questions.
    // Another title keeps `tpl3k` on its right (#255): a template cannot pass for another tool.
    let name = screen.title.as_deref().unwrap_or(TITLE);
    let mark = match screen.title {
        Some(_) => MARK[0].len().max(MARK[1].len()),
        None => 0,
    };
    let room = usize::from(area.width).saturating_sub(mark);
    let logo = logo(name).filter(|l| l[0].width() <= room && area.height >= 14);
    let [head, top, tabs, refused, body, bottom, foot] = Layout::vertical([
        Constraint::Length(if logo.is_some() { 2 } else { 1 }),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(6),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    match logo {
        Some(lines) => frame.render_widget(Paragraph::new(lines.to_vec()), head),
        None => frame.render_widget(title(name, room), head),
    }
    if mark > 0 {
        let mark = Constraint::Length(u16::try_from(mark).unwrap_or(0));
        let [_, right] = Layout::horizontal([Constraint::Min(0), mark]).areas(head);
        let lines = Paragraph::new(MARK.map(Line::raw).to_vec()).right_aligned();
        frame.render_widget(Clear, right);
        frame.render_widget(lines.style(fg(DIM).bg(BG)), right);
    }
    neon(frame, top, "━");
    // The layers asked in silver, a click away; the others, already generated, dimmed.
    let asked = |layer: usize| {
        screen
            .forms
            .iter()
            .position(|(p, _)| pages[*p].layer == layer)
    };
    let names = at
        .layers
        .iter()
        .enumerate()
        .map(|(layer, name)| match asked(layer) {
            Some(tab) if screen.forms[tab].1.visible().is_empty() => {
                Line::styled(format!(" {name} ✓ "), fg(SILVER))
            }
            Some(_) => Line::styled(format!(" {name} "), fg(SILVER)),
            None => Line::styled(format!(" {name} ✓ "), fg(DIM)),
        });
    let tabs = tabs.inner(Margin::new(1, 0));
    frame.render_widget(
        Tabs::new(names.clone())
            .select(page.layer)
            .padding("", "")
            .highlight_style(Style::new().fg(BG).bg(PINK).add_modifier(Modifier::BOLD))
            .divider(Span::styled("│", fg(DIM))),
        tabs,
    );
    screen.tabs = vec![Rect::default(); screen.forms.len()];
    let mut x = tabs.x;
    for (layer, name) in names.enumerate() {
        let width = u16::try_from(name.width()).unwrap_or(u16::MAX);
        if let Some(tab) = asked(layer) {
            screen.tabs[tab] = Rect::new(x, tabs.y, width, 1).intersection(tabs);
        }
        x = x.saturating_add(width + 1);
    }
    let several = screen.forms.len() > 1;
    let form = screen.form();
    if let Some(why) = &at.refused {
        let why = why.lines().collect::<Vec<_>>().join(" · ");
        let line = Span::styled(format!(" ✗ {why}"), fg(RED).add_modifier(Modifier::BOLD));
        frame.render_widget(line, refused);
    }
    // The template's panel on the right, when the questions keep their room: their columns,
    // the spaces between them, the row's mark and the borders; 60 at least, for the help and
    // the buttons in the frame's bottom.
    let table_width = (widths(form).iter().sum::<u16>() + 2 * 4 + 1 + 2).max(60);
    let panel_width = if body.width >= 2 + table_width + INFO {
        INFO
    } else {
        0
    };
    let [table, about] = Layout::horizontal([Constraint::Min(0), Constraint::Length(panel_width)])
        .areas(body.inner(Margin::new(1, 0)));
    let title = if page.new {
        "new questions"
    } else {
        "questions"
    };
    questions(frame, table, form, title, GENERATE);
    if about.width > 0 {
        info(frame, about, page, form);
    }
    neon(frame, bottom, "─");
    frame.render_widget(keys(form, several, false), foot);
    popup(frame, body, screen.form());
}

/// Each column as wide as its content, as drawn: the answers' and the defaults' within a
/// bound.
fn widths(form: &Form) -> [u16; 5] {
    let shown = form.visible();
    let widest = |text: &dyn Fn(&Field) -> String, least: usize, most: usize| {
        let widths = shown
            .iter()
            .map(|&i| Span::raw(text(&form.fields[i])).width());
        let width = widths.max().unwrap_or(0).clamp(least, most);
        u16::try_from(width).unwrap_or(u16::MAX)
    };
    [
        1,
        widest(&|f| f.name.to_owned(), 8, usize::MAX),
        widest(&|f| answer(f).content.into_owned(), 8, 40),
        widest(&|f| default(f.q), 7, 20),
        widest(&|f| format!("{:?}", f.q.kind), 4, 11),
    ]
}

/// The width of the template's panel.
const INFO: u16 = 30;

/// The tab's template: its name, its version (the lock's first, when it moves), its questions,
/// its source.
fn info(frame: &mut Frame, area: Rect, page: &Page, form: &Form) {
    let shown = form.visible();
    let questions = shown.iter().filter(|&&i| !form.is_folder(i)).count();
    let to = page.version.as_deref().unwrap_or("no release").to_owned();
    let version = match &page.from {
        Some(from) => Line::from(vec![
            Span::styled(from.clone(), fg(DIM)),
            Span::styled(" → ", fg(PINK)),
            Span::styled(to, fg(TEAL).add_modifier(Modifier::BOLD)),
        ]),
        None => Line::styled(to, fg(TEAL)),
    };
    let what = if page.new {
        "new questions"
    } else {
        "questions"
    };
    // A credential in the URL stays out of sight.
    let src = crate::git::redact(&page.src);
    let src = src.trim_start_matches("git+");
    let src = src
        .trim_start_matches("https://")
        .trim_end_matches(".git")
        .replace(".git//", "//");
    let lines = vec![
        Line::styled(
            page.spec.template.name.clone(),
            fg(CHROME).add_modifier(Modifier::BOLD),
        ),
        version,
        Line::default(),
        Line::styled(format!("{questions} {what}"), fg(SILVER)),
        Line::default(),
        Line::styled(src, fg(DIM)),
    ];
    let text = Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .block(panel("template", TEAL));
    frame.render_widget(text, area);
}

/// The form's table; `done`: its button that ends it, Generate, or Done in a table's popup.
fn questions(frame: &mut Frame, area: Rect, form: &mut Form, title: &str, done: &str) {
    let shown = form.visible();
    let seen = shown.iter().filter(|&&i| form.fields[i].seen).count();
    // A narrow terminal leaves DEFAULT and TYPE out: the answers get the room.
    let shown_columns = if area.width < 60 { 3 } else { 5 };
    let rows = shown.iter().map(|&i| {
        let f = &form.fields[i];
        let (mark, color) = if f.seen { ("✓", TEAL) } else { ("·", DIM) };
        let mut cells = vec![
            Cell::from(Span::styled(mark, fg(color))),
            Cell::from(Span::styled(f.name.to_owned(), fg(SILVER))),
            Cell::from(answer(f)),
            Cell::from(Span::styled(default(f.q), fg(DIM))),
            Cell::from(Span::styled(
                format!("{:?}", f.q.kind).to_lowercase(),
                fg(DIM),
            )),
        ];
        cells.truncate(shown_columns);
        Row::new(cells)
    });

    // The buttons, right in the frame's bottom; the row's help on the left, cut before them.
    let button = |text: &str, focus: Focus, idle: Style| {
        let style = if form.focus == focus {
            Style::new().fg(BG).bg(PINK).add_modifier(Modifier::BOLD)
        } else {
            idle
        };
        Span::styled(text.to_owned(), style)
    };
    let cancel = button(CANCEL, Focus::Cancel, fg(SILVER));
    let generate = button(
        done,
        Focus::Generate,
        fg(YELLOW).add_modifier(Modifier::BOLD),
    );
    let wide = |s: &str| u16::try_from(s.chars().count()).unwrap_or(0);
    let buttons = wide(CANCEL) + 1 + wide(done);
    let y = area.bottom().saturating_sub(1);
    let generate_x = area.right().saturating_sub(2 + wide(done));
    let cancel_x = generate_x.saturating_sub(1 + wide(CANCEL));
    form.hits.generate = Rect::new(generate_x, y, wide(done), 1);
    form.hits.cancel = Rect::new(cancel_x, y, wide(CANCEL), 1);
    let room = usize::from(area.width.saturating_sub(buttons + 6));
    let help: String = help(form).chars().take(room).collect();

    let mut block = panel(&format!("{title} · {seen}/{} seen", shown.len()), PINK);
    if !help.is_empty() {
        block = block.title_bottom(Span::styled(format!(" {help} "), fg(DIM)));
    }
    let block = block.title_bottom(
        Line::from(vec![cancel, Span::raw(" "), generate, Span::raw(" ")]).right_aligned(),
    );
    let header = ["", "QUESTION", "ANSWER", "DEFAULT", "TYPE"];
    let header = Row::new(header.into_iter().take(shown_columns))
        .style(fg(YELLOW).add_modifier(Modifier::BOLD))
        .bottom_margin(1);
    let mut columns = widths(form).map(Constraint::Length).to_vec();
    columns.truncate(shown_columns);
    // A long name leaves half the room to the rest.
    columns[1] = Constraint::Length(widths(form)[1].min(area.width / 2));
    if shown_columns == 3 {
        columns[2] = Constraint::Min(0);
    }
    let selected = if form.focus == Focus::Table {
        Style::new().bg(VIOLET).add_modifier(Modifier::BOLD)
    } else {
        Style::new()
    };
    let mut table = Table::new(rows, columns).block(block);
    // Nothing to ask: no header, its line instead (#248).
    if !shown.is_empty() {
        table = table.header(header);
    }
    let table = table
        .column_spacing(2)
        .row_highlight_style(selected)
        .highlight_symbol(Span::styled("▌", fg(PINK)));
    frame.render_stateful_widget(table, area, &mut form.table);
    if shown.is_empty() {
        let line = Span::styled(" No question: nothing to answer", fg(SILVER));
        frame.render_widget(
            line,
            Rect::new(area.x + 1, area.y + 1, area.width.saturating_sub(2), 1),
        );
    }
    // Inside the border, under the header and its margin.
    form.hits.rows = Rect::new(
        area.x + 1,
        area.y + 3,
        area.width.saturating_sub(2),
        area.height.saturating_sub(4),
    );
}

/// The keys of the mode; `tabs`: several layers, Tab between them; `inner`: a table's form.
fn keys(form: &Form, tabs: bool, inner: bool) -> Line<'static> {
    match &form.mode {
        Mode::Table(table)
        | Mode::Items {
            open: Some(table), ..
        } => return keys(table, false, true),
        _ => {}
    }
    let field = form.visible().first().map(|_| &form.fields[form.current()]);
    let multi = field.is_some_and(|f| f.q.kind == QuestionType::Multichoice);
    let multiline = field.is_some_and(|f| f.q.multiline);
    if form.quitting {
        let line = match form.mode {
            Mode::Browse => " Esc again to quit, your answers lost; any other key to stay",
            _ => " Esc again to drop the list's changes; any other key to stay",
        };
        return Line::styled(line, fg(RED).add_modifier(Modifier::BOLD));
    }
    let table = [("↑↓", "move"), ("Enter", "edit"), ("r", "reset")];
    let layer: &[_] = if tabs { &[("Tab", "layer")] } else { &[] };
    let (end, esc) = match inner {
        true => ([("Tab", "done"), ("Esc", "cancel")], ("Esc", "cancel")),
        false => ([("Ctrl-S", "generate"), ("Esc", "quit")], ("Esc", "quit")),
    };
    let browse = [&table[..], layer, &end].concat();
    // Nothing to ask (#248): no questions to go up to.
    let up: &[_] = match form.visible().is_empty() {
        true => &[],
        false => &[("↑", "questions")],
    };
    let buttons = [&[("←→", "button"), ("Enter", "press")], up, layer, &[esc]].concat();
    let pairs: &[(&str, &str)] = match (&form.mode, form.focus) {
        (Mode::Browse, Focus::Table) => &browse,
        (Mode::Browse, _) => &buttons,
        (Mode::Edit { .. }, _) if multiline => {
            &[("Enter", "done"), ("Ctrl-J", "new line"), ("Esc", "cancel")]
        }
        (Mode::Edit { .. }, _) => &[("Enter", "done"), ("Esc", "cancel")],
        (Mode::Pick(_), _) if multi => &[
            ("↑↓", "move"),
            ("Space", "tick"),
            ("a", "all"),
            ("Enter", "done"),
            ("Esc", "cancel"),
        ],
        (Mode::Pick(_), _) => &[("↑↓", "move"), ("Enter", "pick"), ("Esc", "cancel")],
        (
            Mode::List {
                typing: Some(_), ..
            },
            _,
        ) => &[("Enter", "next item"), ("Esc", "stop typing")],
        // Its own form's keys, above.
        (Mode::Table(_), _) => &[],
        (Mode::List { .. } | Mode::Items { .. }, _) => &[
            ("↑↓", "move"),
            ("Enter", "edit"),
            ("a", "add"),
            ("d", "delete"),
            ("Alt-↑↓", "reorder"),
            ("Tab", "done"),
            ("Esc", "cancel"),
        ],
    };
    let mut spans = vec![Span::raw(" ")];
    for (key, what) in pairs {
        spans.push(Span::styled(*key, fg(YELLOW).add_modifier(Modifier::BOLD)));
        spans.push(Span::styled(format!(" {what}  "), fg(DIM)));
    }
    Line::from(spans)
}

fn popup(frame: &mut Frame, body: Rect, form: &mut Form) {
    if matches!(form.mode, Mode::Browse) {
        return;
    }
    let field = &form.fields[form.current()];
    let name = field.name;
    let mut lines = vec![Line::styled(help(form), fg(SILVER)), Line::default()];
    let kind = match &mut form.mode {
        Mode::Browse => return,
        // A table's fields: their own table, a popup over the questions.
        Mode::Table(table)
        | Mode::Items {
            open: Some(table), ..
        } => {
            let rows = u16::try_from(table.visible().len()).unwrap_or(u16::MAX);
            let height = (rows + 4).min(body.height);
            let width = (body.width * 5 / 6).max(40).min(body.width);
            let area = Rect::new(
                body.x + (body.width - width) / 2,
                body.y + (body.height - height) / 2,
                width,
                height,
            );
            frame.render_widget(Clear, area);
            frame.render_widget(Block::new().style(Style::new().bg(POPUP)), area);
            questions(frame, area, table, name, DONE);
            return popup(frame, body, table);
        }
        Mode::Items { items, at, .. } => {
            for i in 0..=items.len() {
                let here = i == *at;
                let mut spans = vec![Span::styled(if here { "▌" } else { " " }, fg(PINK))];
                match items.get(i) {
                    Some(item) => spans.extend([
                        Span::styled(format!("{:>2}  ", i + 1), fg(DIM)),
                        Span::styled(cell_text(field.q, item), fg(CHROME)),
                    ]),
                    None => spans.push(Span::styled(" +  add an item", fg(TEAL))),
                }
                let line = Line::from(spans);
                lines.push(if here {
                    line.style(Style::new().bg(VIOLET))
                } else {
                    line
                });
            }
            "items"
        }
        Mode::Edit { text, error } => {
            lines.extend(typed_lines(text, field.q.secret));
            if let Some(why) = error {
                lines.push(Line::default());
                lines.push(Line::styled(why.clone(), fg(RED)));
            }
            if field.q.multiline { "text" } else { "edit" }
        }
        Mode::Pick(at) => {
            let multi = field.q.kind == QuestionType::Multichoice;
            for (i, choice) in field.q.choices.iter().enumerate() {
                let on = match &field.value {
                    toml::Value::Array(items) => items.contains(choice),
                    v => v == choice,
                };
                let mark = match (multi, on) {
                    (true, true) => "◼ ",
                    (true, false) => "◻ ",
                    (false, true) => "● ",
                    (false, false) => "○ ",
                };
                let line = Line::from(vec![
                    // Not by its background alone: a theme's may be close to the popup's.
                    Span::styled(if i == *at { "▌" } else { " " }, fg(PINK)),
                    Span::styled(mark, fg(if on { TEAL } else { DIM })),
                    Span::styled(field.q.label(i), fg(CHROME)),
                ]);
                lines.push(if i == *at {
                    line.style(Style::new().bg(VIOLET))
                } else {
                    line
                });
            }
            if multi { "pick several" } else { "pick one" }
        }
        Mode::List { items, at, typing } => {
            for i in 0..=items.len() {
                let here = i == *at;
                let mut spans = vec![Span::styled(if here { "▌" } else { " " }, fg(PINK))];
                let number = Span::styled(format!("{:>2}  ", i + 1), fg(DIM));
                match (items.get(i), typing.as_ref().filter(|_| here)) {
                    (_, Some(buffer)) => {
                        spans.push(number);
                        spans.extend(typed_lines(buffer, false).remove(0).spans);
                    }
                    (Some(item), None) => {
                        spans.extend([number, Span::styled(item.clone(), fg(CHROME))])
                    }
                    (None, None) => spans.push(Span::styled(" +  add an item", fg(TEAL))),
                }
                let line = Line::from(spans);
                lines.push(if here {
                    line.style(Style::new().bg(VIOLET))
                } else {
                    line
                });
            }
            lines.push(Line::default());
            lines.push(Line::styled("A comma stays inside its item.", fg(DIM)));
            "list"
        }
    };
    let height = u16::try_from(lines.len() + 2)
        .unwrap_or(u16::MAX)
        .min(body.height);
    let width = (body.width * 2 / 3).max(40).min(body.width);
    let area = Rect::new(
        body.x + (body.width - width) / 2,
        body.y + (body.height - height) / 2,
        width,
        height,
    );
    // The line of the cursor stays in a popup too small for every line.
    let cursor_line = match &form.mode {
        Mode::Pick(at) | Mode::List { at, .. } | Mode::Items { at, .. } => 2 + *at,
        // Why it was refused, below the text, stays in view.
        Mode::Edit { text, error: None } => 2 + text.cursor().0,
        _ => lines.len() - 1,
    };
    let below = u16::try_from(cursor_line + 1).unwrap_or(u16::MAX);
    let scroll = below.saturating_sub(height.saturating_sub(2));
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines)
            .scroll((scroll, 0))
            .wrap(Wrap { trim: false })
            .style(Style::new().bg(POPUP))
            .block(panel(&format!("{name} · {kind}"), TEAL)),
        area,
    );
}

/// A text being typed, by line, the cursor where it is; `secret`: each character a dot.
fn typed_lines(text: &TextArea, secret: bool) -> Vec<Line<'static>> {
    let DataCursor(row, col) = text.cursor();
    let line = |(i, l): (usize, &String)| {
        let dots;
        let l = if secret {
            dots = "•".repeat(l.chars().count());
            &dots
        } else {
            l
        };
        if i != row {
            return Line::styled(l.clone(), fg(CHROME));
        }
        let at = l.char_indices().nth(col).map_or(l.len(), |(b, _)| b);
        let mut after = l[at..].chars();
        let under = after.next().map_or_else(|| " ".to_owned(), String::from);
        Line::from(vec![
            Span::styled(l[..at].to_owned(), fg(CHROME)),
            Span::styled(under, Style::new().fg(BG).bg(TEAL)),
            Span::styled(after.as_str().to_owned(), fg(CHROME)),
        ])
    };
    text.lines().iter().enumerate().map(line).collect()
}

/// The selected row's help; for a folder that holds files, what becomes of them.
fn help(form: &Form) -> String {
    if form.visible().is_empty() {
        return String::new();
    }
    let i = form.current();
    let field = &form.fields[i];
    let path = plain(&field.value);
    let full = || std::fs::read_dir(&path).is_ok_and(|mut files| files.next().is_some());
    if form.is_folder(i) && full() {
        return format!("{path} is not empty: its files are kept, or conflicts");
    }
    field.q.help.clone().unwrap_or_default()
}

/// A value in a cell: the label of a choice, the first line of a text, items with `·`.
fn cell_text(q: &Question, v: &toml::Value) -> String {
    let label = |v: &toml::Value| q.label(q.choices.iter().position(|c| c == v).unwrap_or(0));
    match (&q.kind, v) {
        (QuestionType::Bool, v) => if v.as_bool() == Some(true) {
            "yes"
        } else {
            "no"
        }
        .into(),
        (QuestionType::Choice, v) => label(v),
        (QuestionType::Multichoice, toml::Value::Array(items)) => {
            items.iter().map(label).collect::<Vec<_>>().join(", ")
        }
        (_, toml::Value::Array(items)) => items.iter().map(plain).collect::<Vec<_>>().join(" · "),
        (_, toml::Value::String(s)) => match s.split_once('\n') {
            Some((first, _)) => format!("{first} …"),
            None => s.clone(),
        },
        (_, v) => v.to_string(),
    }
}

fn answer(f: &Field) -> Span<'static> {
    let none = f.value.as_array().is_some_and(Vec::is_empty)
        || f.value.as_table().is_some_and(toml::Table::is_empty);
    if none || f.value.as_str() == Some("") {
        let hint = f.q.placeholder.clone().unwrap_or_else(|| "—".into());
        return Span::styled(hint, fg(DIM).add_modifier(Modifier::ITALIC));
    }
    if f.q.secret {
        return Span::styled(SECRET, fg(CHROME));
    }
    let style = if f.q.default.as_ref() == Some(&f.value) {
        fg(CHROME)
    } else {
        // A changed answer: the one stored in the manifest.
        fg(TEAL).add_modifier(Modifier::BOLD)
    };
    Span::styled(cell_text(f.q, &f.value), style)
}

/// A secret's answer or default, as shown: never its text.
const SECRET: &str = "••••••";

fn default(q: &Question) -> String {
    match &q.default {
        Some(toml::Value::String(s)) if q.secret && !s.is_empty() => SECRET.into(),
        None => "—".into(),
        Some(toml::Value::String(s)) if s.is_empty() => "\"\"".into(),
        Some(toml::Value::Array(a)) if a.is_empty() => "[]".into(),
        Some(v) => cell_text(q, v),
    }
}

/// What the terminal shows of colours.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Colors {
    Rgb,
    /// The 256 colours of `xterm-256color`.
    Indexed,
    /// The 16 ANSI colours, on black.
    Ansi,
    /// The `terminal` theme: the 16, on the terminal's background.
    Terminal,
    /// `NO_COLOR`, the `none` theme: none, what is lit in reverse video.
    None,
}

impl Colors {
    /// For the user's `theme`, from the environment; `always`: `--color always`, past
    /// `NO_COLOR`.
    pub fn detect(theme: Option<&str>, always: bool) -> Self {
        Self::from_env(theme, always, |name| std::env::var(name).ok())
    }

    fn from_env(theme: Option<&str>, always: bool, var: impl Fn(&str) -> Option<String>) -> Self {
        let set = |name| var(name).filter(|v| !v.is_empty());
        if (set("NO_COLOR").is_some() && !always) || theme == Some("none") {
            Self::None
        } else if theme == Some("terminal") {
            Self::Terminal
        } else if cfg!(windows)
            || matches!(set("COLORTERM").as_deref(), Some("truecolor" | "24bit"))
            || set("TERM").is_some_and(|t| t.ends_with("-direct"))
        {
            // Windows' terminals have RGB without saying so; `xterm-direct` says it in TERM.
            Self::Rgb
        } else if set("TERM").is_some_and(|t| t.contains("256")) {
            Self::Indexed
        } else {
            Self::Ansi
        }
    }
}

/// The frame's colours, the theme's constants once drawn, as the palette and the terminal have
/// them. The 16 colours have no room for a palette: the theme's fixed choice stays readable.
pub fn paint(buffer: &mut Buffer, colors: Colors, palette: &Palette) {
    let own = *palette != Palette::default() && matches!(colors, Colors::Rgb | Colors::Indexed);
    if own {
        for cell in &mut buffer.content {
            (cell.fg, cell.bg) = (themed(cell.fg, palette), themed(cell.bg, palette));
        }
    }
    if colors == Colors::Rgb {
        return;
    }
    for cell in &mut buffer.content {
        if colors == Colors::None {
            // A lit background (the selected row, a focused button, the cursor) in reverse.
            if ![BG, POPUP, Color::Reset].contains(&cell.bg) {
                cell.modifier.insert(Modifier::REVERSED);
            }
            (cell.fg, cell.bg) = (Color::Reset, Color::Reset);
        } else {
            (cell.fg, cell.bg) = (fewer(cell.fg, colors, false), fewer(cell.bg, colors, true));
        }
    }
}

/// The palette's colour for one of the theme's.
fn themed(c: Color, palette: &Palette) -> Color {
    let Color::Rgb(red, ..) = c else { return c };
    let rgb = |Rgb([r, g, b])| Color::Rgb(r, g, b);
    match c {
        BG => rgb(palette.background),
        POPUP => rgb(palette.popup),
        VIOLET => rgb(palette.selection),
        CHROME => rgb(palette.text),
        SILVER => rgb(palette.label),
        DIM => rgb(palette.muted),
        PINK => rgb(palette.accent),
        TEAL => rgb(palette.secondary),
        YELLOW => rgb(palette.highlight),
        RED => rgb(palette.error),
        // The logo's: no key of its own, nor a mix that no contrast check has seen.
        ORANGE => rgb(palette.accent),
        // The neon line, from PINK to TEAL: its red says how far.
        _ => {
            let far = f32::from(0xff - red) / f32::from(0xffu8 - 0x22);
            mix(palette.accent.0, palette.secondary.0, far.min(1.0))
        }
    }
}

/// The colour at `t`, 0 to 1, between two.
fn mix(from: [u8; 3], to: [u8; 3], t: f32) -> Color {
    let at = |k: usize| {
        let (a, b) = (f32::from(from[k]), f32::from(to[k]));
        // Between two bytes: in 0..=255.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let c = (a + (b - a) * t).round() as u8;
        c
    };
    Color::Rgb(at(0), at(1), at(2))
}

/// An RGB colour in the 256 or the 16 colours.
fn fewer(c: Color, colors: Colors, background: bool) -> Color {
    let Color::Rgb(r, g, b) = c else { return c };
    if colors == Colors::Indexed {
        // The popup a grey lighter than the screen, which is 233 as it.
        return Color::Indexed(if c == POPUP { 235 } else { indexed(r, g, b) });
    }
    // The theme's own, chosen so that each stays apart, on black: a light terminal's white
    // would hide the light text.
    // The terminal theme: its own background, its own text colour on it (light or dark).
    let own = colors == Colors::Terminal;
    let (back, text, quiet) = match own {
        true => (Color::Reset, Color::Reset, Color::Reset),
        false => (Color::Black, Color::White, Color::Gray),
    };
    let named = [
        // As a text's colour, on a lit background (a title, a button): dark on any terminal.
        (BG, if background { back } else { Color::Black }),
        (POPUP, back),
        (CHROME, text),
        (SILVER, quiet),
        (DIM, Color::DarkGray),
        (TEAL, Color::Cyan),
        (YELLOW, Color::Yellow),
        (ORANGE, Color::LightRed),
        (PINK, Color::Magenta),
        (RED, Color::Red),
        (VIOLET, Color::Blue),
    ];
    if let Some((_, named)) = named.iter().find(|(rgb, _)| *rgb == c) {
        return *named;
    }
    // Between them (the neon line): the nearest of xterm's 16.
    let ansi = [
        (Color::Black, [0, 0, 0]),
        (Color::Red, [205, 0, 0]),
        (Color::Green, [0, 205, 0]),
        (Color::Yellow, [205, 205, 0]),
        (Color::Blue, [0, 0, 238]),
        (Color::Magenta, [205, 0, 205]),
        (Color::Cyan, [0, 205, 205]),
        (Color::Gray, [229, 229, 229]),
        (Color::DarkGray, [127, 127, 127]),
        (Color::LightRed, [255, 0, 0]),
        (Color::LightGreen, [0, 255, 0]),
        (Color::LightYellow, [255, 255, 0]),
        (Color::LightBlue, [92, 92, 255]),
        (Color::LightMagenta, [255, 0, 255]),
        (Color::LightCyan, [0, 255, 255]),
        (Color::White, [255, 255, 255]),
    ];
    let far = |[x, y, z]: [u8; 3]| distance([r, g, b], [x, y, z]);
    ansi.iter()
        .min_by_key(|(_, rgb)| far(*rgb))
        .map_or(c, |(named, _)| *named)
}

/// The nearest of the 256 colours: the 6×6×6 cube or the 24 greys.
fn indexed(r: u8, g: u8, b: u8) -> u8 {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let level = |v: u8| {
        (0..6u8)
            .min_by_key(|&i| LEVELS[usize::from(i)].abs_diff(v))
            .unwrap_or(0)
    };
    let (i, j, k) = (level(r), level(g), level(b));
    let cube = [
        LEVELS[usize::from(i)],
        LEVELS[usize::from(j)],
        LEVELS[usize::from(k)],
    ];
    let grey = ((u16::from(r) + u16::from(g) + u16::from(b)) / 3).saturating_sub(3) / 10;
    let grey = u8::try_from(grey.min(23)).unwrap_or(23);
    let level_grey = 8 + 10 * grey;
    if distance([r, g, b], [level_grey; 3]) < distance([r, g, b], cube) {
        232 + grey
    } else {
        16 + 36 * i + 6 * j + k
    }
}

fn distance(a: [u8; 3], b: [u8; 3]) -> u32 {
    a.iter()
        .zip(b)
        .map(|(&x, y)| u32::from(x.abs_diff(y)).pow(2))
        .sum()
}

fn fg(c: Color) -> Style {
    Style::new().fg(c)
}

fn panel(title: &str, color: Color) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(fg(color))
        .padding(Padding::horizontal(1))
        .title(Span::styled(
            format!(" {} ", title.to_uppercase()),
            Style::new().fg(BG).bg(color).add_modifier(Modifier::BOLD),
        ))
}

const TITLE: &str = "TEMPLATOR 3000";

/// The title's letters and their colours: chrome, then the last word in the sunset.
fn letters(title: &str) -> Vec<(char, Color)> {
    let chars: Vec<char> = title.trim().chars().collect();
    let last = chars.iter().rposition(|c| *c == ' ').map_or(0, |i| i + 1);
    let color = |i: usize| match i.checked_sub(last) {
        // `last - 1`: without the space.
        None => [CHROME, SILVER, DIM][(i * 3 / (last - 1)).min(2)],
        Some(0) => YELLOW,
        Some(_) if i + 1 == chars.len() => PINK,
        Some(_) => ORANGE,
    };
    chars
        .iter()
        .enumerate()
        .map(|(i, c)| (*c, color(i)))
        .collect()
}

/// A letter in half blocks, two lines, as ratatui's own logo: 4 pixels high. The `0` square, not
/// to be read as the `O`. An accented letter, for one, has none.
fn big(letter: char) -> Option<[&'static str; 2]> {
    Some(match letter.to_ascii_uppercase() {
        'A' => ["▄▀▀▄", "█▀▀█"],
        'B' => ["█▄▄ ", "█▄▄▀"],
        'C' => ["▄▀▀▀", "▀▄▄▄"],
        'D' => ["█▀▀▄", "█▄▄▀"],
        'E' => ["██▀▀", "█▄▄▄"],
        'F' => ["██▀▀", "█   "],
        'G' => ["▄▀▀▀", "▀▄▄█"],
        'H' => ["█  █", "█▀▀█"],
        'I' => ["██", "██"],
        'J' => ["   █", "▀▄▄▀"],
        'K' => ["█ ▄▀", "█▀▄ "],
        'L' => ["█   ", "█▄▄▄"],
        'M' => ["█▄ ▄█", "█ ▀ █"],
        'N' => ["█▄ █", "█ ▀█"],
        'O' => ["▄▀▀▄", "▀▄▄▀"],
        'P' => ["█▀▀▄", "█▀▀ "],
        'Q' => ["▄▀▀▄", "▀▄█▄"],
        'R' => ["█▀▀▄", "█▀▀▄"],
        'S' => ["▄▀▀▀", "▄▄▄▀"],
        'T' => ["▀▀██▀▀", "  ██  "],
        'U' => ["█  █", "▀▄▄▀"],
        'V' => ["█   █", " ▀▄▀ "],
        'W' => ["█   █", "█▄▀▄█"],
        'X' => ["▀▄▄▀", "▄▀▀▄"],
        'Y' => ["▀▄ ▄▀", "  █  "],
        'Z' => ["▀▀▀█▀", "▄█▄▄▄"],
        '0' => ["█▀▀█", "█▄▄█"],
        '1' => ["▄█ ", "▄█▄"],
        '2' => ["▀▀▀▄", "▄█▄▄"],
        '3' => ["▀▀█▀", "▄▄█▀"],
        '4' => ["█  █", "▀▀▀█"],
        '5' => ["█▀▀▀", "▄▄▄▀"],
        '6' => ["█▄▄▄", "█▄▄█"],
        '7' => ["▀▀▀█", "  █ "],
        '8' => ["█▄▄█", "█▄▄█"],
        '9' => ["█▀▀█", "▀▀▀█"],
        '-' => ["▄▄▄", "   "],
        '.' => [" ", "▄"],
        ' ' => [" ", " "],
        _ => return None,
    })
}

/// The title in big letters, on two lines; none when one of them is not drawn.
fn logo(title: &str) -> Option<[Line<'static>; 2]> {
    let letters = letters(title);
    let mut lines = [Line::raw(" "), Line::raw(" ")];
    for (i, (letter, color)) in letters.iter().enumerate() {
        let gap = if i + 1 == letters.len() { "" } else { " " };
        for (line, half) in lines.iter_mut().zip(big(*letter)?) {
            line.push_span(Span::styled(format!("{half}{gap}"), fg(*color)));
        }
    }
    Some(lines)
}

/// The title on one line, its letters spaced when they fit in `width`.
fn title(title: &str, width: usize) -> Line<'static> {
    let line = |gap: &str| {
        let mut line = Line::raw(" ");
        for (c, color) in letters(title) {
            let style = fg(color).add_modifier(Modifier::BOLD);
            line.push_span(Span::styled(format!("{c}{gap}"), style));
        }
        line
    };
    let spaced = line(" ");
    if spaced.width() <= width {
        spaced
    } else {
        line("")
    }
}

/// A line going from pink to teal, cell by cell.
fn neon(frame: &mut Frame, area: Rect, symbol: &str) {
    let (from, to) = ([0xffu8, 0x3d, 0x8b], [0x22u8, 0xd3, 0xc5]);
    // A terminal of a few rows leaves no room for it.
    if area.height == 0 {
        return;
    }
    let buf = frame.buffer_mut();
    for x in 0..area.width {
        let t = f32::from(x) / f32::from(area.width.max(2) - 1);
        buf[(area.x + x, area.y)]
            .set_symbol(symbol)
            .set_fg(mix(from, to, t));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::state::Outcome;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use tpl3k_core::model::TemplateSpec;

    const SPEC: &str = r#"
[template]
name = "t"

[questions.name]
type = "string"
help = "Project name"
default = "app"

[questions.author]
type = "string"
default = ""
placeholder = "Jane Doe"

[questions.keywords]
type = "list"
help = "Keywords of the package"
default = []
"#;

    /// The page of layer `python`, after `base`.
    fn page(spec: &TemplateSpec) -> Page<'_> {
        Page {
            layer: 1,
            spec,
            given: toml::Table::new(),
            version: Some("1.2.0".into()),
            from: None,
            src: "gh:org/python".into(),
            new: false,
        }
    }

    /// The screen of one form, drawn.
    fn screen<'a>(form: Form<'a>, spec: &TemplateSpec, at: &Context) -> (Vec<String>, Screen<'a>) {
        let mut screen = Screen::new(vec![form], 0);
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        let pages = [page(spec)];
        terminal.draw(|f| draw(f, at, &pages, &mut screen)).unwrap();
        let buffer = terminal.backend().buffer();
        let lines = (0..20)
            .map(|y| (0..80).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect();
        (lines, screen)
    }

    #[test]
    fn colours_follow_the_terminal() {
        let env = |pairs: &'static [(&str, &str)]| {
            Colors::from_env(None, false, move |name| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| (*v).to_owned())
            })
        };
        assert_eq!(
            env(&[("NO_COLOR", "1"), ("COLORTERM", "truecolor")]),
            Colors::None
        );
        if !cfg!(windows) {
            assert_eq!(
                env(&[("NO_COLOR", ""), ("COLORTERM", "truecolor")]),
                Colors::Rgb
            );
            assert_eq!(env(&[("TERM", "xterm-256color")]), Colors::Indexed);
            assert_eq!(env(&[("TERM", "xterm")]), Colors::Ansi);
            assert_eq!(env(&[("TERM", "xterm-direct")]), Colors::Rgb);
        }
        assert_eq!(
            Colors::from_env(Some("none"), false, |_| None),
            Colors::None
        );
        let terminal = Colors::from_env(Some("terminal"), false, |_| None);
        assert_eq!(terminal, Colors::Terminal);
        let no_color = |name: &str| (name == "NO_COLOR").then(|| "1".to_owned());
        assert_eq!(
            Colors::from_env(Some("terminal"), false, no_color),
            Colors::None
        );
        // `--color always` wins over NO_COLOR, not over the theme `none`.
        assert_eq!(
            Colors::from_env(Some("terminal"), true, no_color),
            Colors::Terminal
        );
        assert_eq!(Colors::from_env(Some("none"), true, no_color), Colors::None);
        assert_eq!(indexed(0, 0, 0), 16);
        assert_eq!(indexed(255, 255, 255), 231);
        assert_eq!(indexed(0x14, 0x14, 0x1c), 233);
        assert_eq!(indexed(0xff, 0x3d, 0x8b), 16 + 36 * 5 + 6 + 2);
    }

    #[test]
    fn fewer_colours_keep_the_selection_visible() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let pages = [page(&spec)];
        let drawn = |colors| {
            let form = Form::new(&spec, &given, &toml::Table::new(), None);
            let mut screen = Screen::new(vec![form], 0);
            let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
            terminal
                .draw(|f| {
                    draw(f, &context(), &pages, &mut screen);
                    paint(f.buffer_mut(), colors, &Palette::default());
                })
                .unwrap();
            terminal.backend().buffer().clone()
        };
        // The selected row's name, `name`, in the table.
        let row = |buffer: &Buffer| {
            let y = (0..20)
                .find(|&y| {
                    (0..80)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                        .contains("▌✓  name")
                })
                .unwrap();
            let x = (0..80).find(|&x| buffer[(x, y)].symbol() == "n").unwrap();
            buffer[(x, y)].clone()
        };
        let none = drawn(Colors::None);
        let cell = row(&none);
        assert!(cell.modifier.contains(Modifier::REVERSED), "{cell:?}");
        assert!(
            none.content
                .iter()
                .all(|c| c.fg == Color::Reset && c.bg == Color::Reset)
        );
        let ansi = drawn(Colors::Ansi);
        assert_eq!(row(&ansi).bg, Color::Blue);
        assert!(
            ansi.content
                .iter()
                .all(|c| !matches!(c.fg, Color::Rgb(..)) && !matches!(c.bg, Color::Rgb(..)))
        );
        assert!(matches!(row(&drawn(Colors::Indexed)).bg, Color::Indexed(_)));
        // The terminal's background, its own colours for the rest.
        let terminal = drawn(Colors::Terminal);
        assert_eq!(row(&terminal).bg, Color::Blue);
        assert_eq!(terminal[(0, 0)].bg, Color::Reset);
    }

    #[test]
    fn a_narrow_terminal_shows_the_answers() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let form = Form::new(&spec, &given, &toml::Table::new(), None);
        let mut screen = Screen::new(vec![form], 0);
        let mut terminal = Terminal::new(TestBackend::new(40, 14)).unwrap();
        let pages = [page(&spec)];
        terminal
            .draw(|f| draw(f, &context(), &pages, &mut screen))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text = (0..14)
            .map(|y| (0..40).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!text.contains("DEFAULT"), "{text}");
        assert!(text.contains("QUESTION  ANSWER"), "{text}");
        assert!(text.contains("Jane Doe"), "{text}");
    }

    #[test]
    fn the_logo_when_it_fits() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let form = Form::new(&spec, &given, &toml::Table::new(), None);
        let mut screen = Screen::new(vec![form], 0);
        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        let pages = [Page {
            from: Some("1.1.0".into()),
            ..page(&spec)
        }];
        terminal
            .draw(|f| draw(f, &context(), &pages, &mut screen))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let line = |y| {
            (0..100)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        };
        let (first, second) = (line(0), line(1));
        let colors: Vec<_> = letters(TITLE).into_iter().map(|(_, c)| c).collect();
        assert_eq!(colors[..3], [CHROME; 3]);
        assert_eq!(colors[3..6], [SILVER; 3]);
        assert_eq!(colors[6..9], [DIM; 3]);
        assert_eq!(colors[10..], [YELLOW, ORANGE, ORANGE, PINK]);
        assert!(first.starts_with(" ▀▀██▀▀ ██▀▀ █▄ ▄█"), "{first}");
        assert!(second.starts_with("   ██   █▄▄▄ █ ▀ █"), "{second}");
        assert!(
            second.trim_end().ends_with("▄▄█▀ █▄▄█ █▄▄█ █▄▄█"),
            "{second}"
        );
        // The template's panel, on the right of the questions.
        let text = (0..20).map(line).collect::<Vec<_>>().join("\n");
        for part in [
            "TEMPLATE",
            "│ t ",
            "1.1.0 → 1.2.0",
            "3 questions",
            "gh:org/python",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
    }

    #[test]
    fn another_title_and_palette() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let pages = [page(&spec)];
        let palette = "background = \"#fdf6e3\"\npopup = \"#eee8d5\"\nselection = \"#d5e5f5\"\n\
                       text = \"#002b36\"\nlabel = \"#073642\"\nmuted = \"#586e75\"\n\
                       accent = \"#b03060\"\nsecondary = \"#006060\"\nhighlight = \"#705000\"\n\
                       error = \"#a00000\"";
        let palette: Palette = toml::from_str(palette).unwrap();
        let drawn = |title: Option<&str>, colors, palette: &Palette, width: u16, height: u16| {
            let form = Form::new(&spec, &given, &toml::Table::new(), None);
            let mut screen = Screen::new(vec![form], 0);
            screen.title = title.map(str::to_owned);
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|f| {
                    draw(f, &context(), &pages, &mut screen);
                    paint(f.buffer_mut(), colors, palette);
                })
                .unwrap();
            terminal.backend().buffer().clone()
        };
        let line = |buffer: &Buffer, y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        };
        // Big letters when each is drawn and they fit, else one line; `tpl3k` always.
        let default = Palette::default();
        let title = |title, width, height| {
            let buffer = drawn(Some(title), Colors::Rgb, &default, width, height);
            (line(&buffer, 0), line(&buffer, 1))
        };
        let (first, second) = title("Acme CI", 80, 20);
        assert!(
            first.starts_with(" ▄▀▀▄ ▄▀▀▀ █▄ ▄█ ██▀▀   ▄▀▀▀ ██ "),
            "{first}"
        );
        assert!(
            second.starts_with(" █▀▀█ ▀▄▄▄ █ ▀ █ █▄▄▄   ▀▄▄▄ ██ "),
            "{second}"
        );
        assert!(first.ends_with(" tpl3k "), "{first}");
        assert!(second.ends_with(MARK[1]), "{second}");
        for (name, width, height, expected) in [
            ("Équipe", 80, 20, " É q u i p e "),
            ("Acme CI", 80, 12, " A c m e   C I "),
            ("Acme CI", 20, 20, " Acme CI "),
        ] {
            let (first, second) = title(name, width, height);
            assert!(first.starts_with(expected), "{first}");
            assert!(first.ends_with(" tpl3k "), "{first}");
            assert!(second.starts_with("━"), "{second}");
        }
        let long = "A".repeat(40);
        assert!(title(&long, 20, 20).0.ends_with("A  tpl3k "));
        assert!(!line(&drawn(None, Colors::Rgb, &default, 80, 20), 0).contains("tpl3k"));

        // Every colour is the palette's; the neon line goes from its accent to its secondary.
        let own = drawn(None, Colors::Rgb, &palette, 80, 20);
        let rgb = |Rgb([r, g, b])| Color::Rgb(r, g, b);
        assert_eq!(own[(0, 0)].bg, rgb(palette.background));
        assert_eq!(own[(0, 2)].fg, rgb(palette.accent));
        assert_eq!(own[(79, 2)].fg, rgb(palette.secondary));
        let backs = [palette.background, palette.popup, palette.selection];
        let marks = [palette.accent, palette.secondary, palette.highlight];
        for cell in &own.content {
            let known = backs.iter().chain(&marks).any(|c| rgb(*c) == cell.bg);
            assert!(known, "{cell:?}");
        }
        // The default palette is the theme's constants.
        let same = drawn(None, Colors::Rgb, &default, 80, 20);
        for cell in &same.content {
            assert_eq!(themed(cell.bg, &default), cell.bg);
            if cell.symbol() != "━" && cell.symbol() != "─" && cell.fg != ORANGE {
                assert_eq!(themed(cell.fg, &default), cell.fg);
            }
        }
        // The 16 colours keep the fixed choice.
        let ansi = |palette| drawn(None, Colors::Ansi, palette, 80, 20);
        assert_eq!(ansi(&palette), ansi(&default));
    }

    fn context() -> Context<'static> {
        Context {
            layers: vec!["base", "python"],
            current: 0,
            refused: None,
            folder: None,
            color: None,
            look: None,
        }
    }

    #[test]
    fn the_screen() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let form = Form::new(&spec, &given, &toml::Table::new(), None);
        let (lines, mut screen) = screen(form, &spec, &context());
        let form = screen.form();
        let text = lines.join("\n");
        // The logo fits in 80 columns; no room for the template's panel.
        assert!(lines[0].starts_with(" ▀▀██▀▀ ██▀▀ █▄ ▄█"), "{text}");
        assert!(lines[3].contains("base ✓ │ python"), "{text}");
        assert!(!text.contains("TEMPLATE"), "{text}");
        assert!(text.contains("QUESTIONS · 1/3 SEEN"), "{text}");
        assert!(text.contains("name      app"), "{text}");
        assert!(text.contains("author    Jane Doe"), "{text}");
        assert!(text.contains("keywords  —"), "{text}");
        assert!(text.contains(" Project name "), "{text}");
        assert!(lines[19].contains("Ctrl-S generate"), "{text}");
        // The buttons where a click finds them.
        let row = &lines[usize::from(form.hits.generate.y)];
        let at = |r: Rect| {
            row.chars()
                .skip(usize::from(r.x))
                .take(usize::from(r.width))
                .collect::<String>()
        };
        assert_eq!(at(form.hits.generate), GENERATE, "{text}");
        assert_eq!(at(form.hits.cancel), CANCEL, "{text}");
        assert_eq!(form.hits.rows.y, 8, "{text}");
        assert!(lines[8].contains("name"), "{text}");
    }

    #[test]
    fn a_popup() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        form.table.select(Some(2));
        form.mode = Mode::List {
            items: vec!["web".into(), "api, v2".into()],
            at: 2,
            typing: Some(crate::ui::state::editor("sh")),
        };
        let text = screen(form, &spec, &context()).0.join("\n");
        assert!(text.contains("KEYWORDS · LIST"), "{text}");
        assert!(text.contains(" 1  web"), "{text}");
        assert!(text.contains(" 2  api, v2"), "{text}");
        assert!(text.contains("▌ 3  sh"), "{text}");
        assert!(text.contains("Enter next item"), "{text}");
    }

    #[test]
    fn a_template_cannot_reach_the_terminal() {
        let spec = "[template]\nname = \"t\"\n[questions.name]\ntype = \"string\"\n\
                    help = \"a \\u001b]0;owned\\u0007\\u001b[2J b\"\ndefault = \"x\\u001b[31m\"\n";
        let spec = TemplateSpec::parse(spec).unwrap();
        let given = toml::Table::new();
        let form = Form::new(&spec, &given, &toml::Table::new(), None);
        let (lines, _) = screen(form, &spec, &context());
        assert!(!lines.concat().contains(char::is_control), "{lines:?}");
        let text = lines.join("\n");
        assert!(text.contains("a ]0;owned[2J b"), "{text}");
    }

    #[test]
    fn a_tiny_terminal() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let form = Form::new(&spec, &given, &toml::Table::new(), None);
        let mut screen = Screen::new(vec![form], 0);
        let pages = [page(&spec)];
        for (width, height) in [(80, 4), (10, 1), (1, 1)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|f| draw(f, &context(), &pages, &mut screen))
                .unwrap();
        }
    }

    #[test]
    fn refused_answers_and_a_long_popup() {
        let mut spec =
            String::from("[template]\nname = \"t\"\n[questions.n]\ntype = \"choice\"\nchoices = [");
        spec.push_str(
            &(1..=30)
                .map(|i| format!("\"c{i}\""))
                .collect::<Vec<_>>()
                .join(", "),
        );
        spec.push_str("]\ndefault = \"c1\"\n");
        let spec = TemplateSpec::parse(&spec).unwrap();
        let given = toml::Table::new();
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        form.mode = Mode::Pick(25);
        let mut at = context();
        at.refused = Some("n: c1 is refused\nby a check".into());
        let text = screen(form, &spec, &at).0.join("\n");
        assert!(text.contains("✗ n: c1 is refused · by a check"), "{text}");
        assert!(text.contains("▌○ c26"), "{text}");
    }

    #[test]
    fn tabs_switch_layers_and_generate_checks_them_all() {
        use ratatui::crossterm::event::{
            KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers, MouseButton, MouseEvent,
            MouseEventKind,
        };
        let key = |code| KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        };
        let spec = TemplateSpec::parse(SPEC).unwrap();
        // A second layer whose text must not be empty: Generate refuses it.
        let other = "[template]\nname = \"ci\"\n[questions.token]\ntype = \"string\"\n\
                     validate = \".\"\n";
        let other = TemplateSpec::parse(other).unwrap();
        let given = toml::Table::new();
        let pages = [
            Page {
                layer: 0,
                ..page(&spec)
            },
            Page {
                layer: 2,
                spec: &other,
                given: toml::Table::new(),
                version: None,
                from: None,
                src: "./ci".into(),
                new: true,
            },
        ];
        let forms = vec![
            Form::new(&spec, &given, &toml::Table::new(), None),
            Form::new(&other, &given, &toml::Table::new(), None),
        ];
        let mut screen = Screen::new(forms, 0);
        let at = Context {
            layers: vec!["python", "base", "ci"],
            ..context()
        };
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        terminal
            .draw(|f| draw(f, &at, &pages, &mut screen))
            .unwrap();
        let line: String = (0..80)
            .map(|x| terminal.backend().buffer()[(x, 3)].symbol())
            .collect();
        assert!(line.contains("python │ base ✓ │ ci"), "{line}");
        let title: String = (0..80)
            .map(|x| terminal.backend().buffer()[(x, 5)].symbol())
            .collect();
        assert!(title.contains(" QUESTIONS · 1/3 SEEN"), "{title}");
        let keys: String = (0..80)
            .map(|x| terminal.backend().buffer()[(x, 19)].symbol())
            .collect();
        assert!(keys.contains("r reset  Tab layer"), "{keys}");
        // Tab and Shift-Tab (or `]` and `[`), round the tabs.
        assert_eq!(screen.key(key(KeyCode::Tab)), Outcome::Open);
        assert_eq!(screen.tab, 1);
        screen.key(key(KeyCode::Char(']')));
        assert_eq!(screen.tab, 0);
        screen.key(key(KeyCode::BackTab));
        assert_eq!(screen.tab, 1);
        screen.key(key(KeyCode::Char('[')));
        assert_eq!(screen.tab, 0);
        // Generate from the first tab shows the second, its refused text open.
        let ctrl_s = KeyEvent {
            modifiers: KeyModifiers::CONTROL,
            ..key(KeyCode::Char('s'))
        };
        assert_eq!(screen.key(ctrl_s), Outcome::Open);
        assert_eq!(screen.tab, 1);
        assert!(matches!(
            screen.form().mode,
            Mode::Edit { error: Some(_), .. }
        ));
        // An updated layer's tab: its questions are new.
        terminal
            .draw(|f| draw(f, &at, &pages, &mut screen))
            .unwrap();
        let title: String = (0..80)
            .map(|x| terminal.backend().buffer()[(x, 5)].symbol())
            .collect();
        assert!(title.contains("NEW QUESTIONS · 1/1 SEEN"), "{title}");
        screen.key(key(KeyCode::Char('x')));
        screen.key(key(KeyCode::Enter));
        // A click on the first tab.
        let tab = screen.tabs[0];
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: tab.x,
            row: tab.y,
            modifiers: KeyModifiers::NONE,
        };
        screen.mouse(click);
        assert_eq!(screen.tab, 0);
        assert_eq!(screen.key(ctrl_s), Outcome::Generate);
    }

    #[test]
    fn a_tab_with_nothing_to_ask() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let none = TemplateSpec::parse("[template]\nname = \"python\"\n").unwrap();
        let given = toml::Table::new();
        let pages = [
            Page {
                layer: 0,
                ..page(&spec)
            },
            page(&none),
        ];
        let empty = || Form::new(&none, &given, &toml::Table::new(), None);
        assert!(Screen::new(vec![empty()], 0).is_empty());
        // The screen opens on the first tab with a question.
        let first = Form::new(&spec, &given, &toml::Table::new(), None);
        assert_eq!(Screen::new(vec![empty(), first], 0).tab, 1);
        let forms = vec![Form::new(&spec, &given, &toml::Table::new(), None), empty()];
        let mut screen = Screen::new(forms, 0);
        assert!(!screen.is_empty());
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        let mut text = |screen: &mut Screen| {
            terminal
                .draw(|f| draw(f, &context(), &pages, screen))
                .unwrap();
            let buffer = terminal.backend().buffer();
            (0..20)
                .map(|y| (0..80).map(|x| buffer[(x, y)].symbol()).collect::<String>())
                .collect::<Vec<_>>()
        };
        let lines = text(&mut screen);
        assert!(lines[3].contains("base │ python ✓"), "{}", lines.join("\n"));
        // Its tab opens: a line instead of the table, the buttons' keys.
        screen.key(KeyEvent::from(KeyCode::Tab));
        assert_eq!(screen.tab, 1);
        let lines = text(&mut screen);
        let all = lines.join("\n");
        assert!(lines[6].contains("No question: nothing to answer"), "{all}");
        assert!(!all.contains("TYPE"), "{all}");
        assert!(all.contains("QUESTIONS · 0/0 SEEN"), "{all}");
        assert!(lines[19].contains("Enter press  Tab layer"), "{all}");
        assert!(!lines[19].contains("questions"), "{all}");
        // No row to go up to; Enter on Generate generates.
        screen.key(KeyEvent::from(KeyCode::Up));
        screen.key(KeyEvent::from(KeyCode::Down));
        assert_eq!(screen.form().focus, Focus::Generate);
        let ctrl_s = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert_eq!(screen.key(ctrl_s), Outcome::Generate);
        assert_eq!(
            screen.key(KeyEvent::from(KeyCode::Enter)),
            Outcome::Generate
        );
        // Esc twice quits, as in any tab.
        assert_eq!(screen.key(KeyEvent::from(KeyCode::Esc)), Outcome::Open);
        assert_eq!(screen.key(KeyEvent::from(KeyCode::Esc)), Outcome::Cancel);
    }
}

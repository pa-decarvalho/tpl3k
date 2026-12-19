//! The screen's drawing, in the year 3000 theme of the README's banner (`docs/assets/draw.py`).

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Cell, Clear, Padding, Paragraph, Row, Table, Tabs, Wrap,
};
use tpl3k_core::model::{Question, QuestionType};

use super::Context;
use super::state::{Field, Focus, Form, Mode, plain};

const BG: Color = Color::Rgb(0x14, 0x14, 0x1c);
const POPUP: Color = Color::Rgb(0x12, 0x0a, 0x2c);
const CHROME: Color = Color::Rgb(0xee, 0xf1, 0xf6);
const SILVER: Color = Color::Rgb(0xc9, 0xce, 0xd6);
const DIM: Color = Color::Rgb(0x8a, 0x90, 0xa0);
const TEAL: Color = Color::Rgb(0x22, 0xd3, 0xc5);
const AQUA: Color = Color::Rgb(0xa8, 0xff, 0xf6);
const YELLOW: Color = Color::Rgb(0xff, 0xd2, 0x3f);
const ORANGE: Color = Color::Rgb(0xff, 0x7a, 0x1a);
const PINK: Color = Color::Rgb(0xff, 0x3d, 0x8b);
const RED: Color = Color::Rgb(0xff, 0x55, 0x55);
const VIOLET: Color = Color::Rgb(0x2b, 0x10, 0x55);

const CANCEL: &str = " [ Cancel ] ";
const GENERATE: &str = " Generate ▶ ";

pub fn draw(frame: &mut Frame, at: &Context, form: &mut Form) {
    frame.render_widget(Block::new().style(Style::new().bg(BG)), frame.area());
    let [head, top, tabs, refused, body, bottom, foot] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(6),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    frame.render_widget(title(), head);
    let template = Span::styled(format!("{} ", at.template), fg(AQUA));
    frame.render_widget(Paragraph::new(template).right_aligned(), head);
    neon(frame, top, "━");
    let names = at.layers.iter().enumerate().map(|(i, name)| {
        let done = if i < at.current { " ✓" } else { "" };
        format!(" {name}{done} ")
    });
    frame.render_widget(
        Tabs::new(names)
            .select(at.current)
            .style(fg(SILVER))
            .highlight_style(Style::new().fg(BG).bg(PINK).add_modifier(Modifier::BOLD))
            .divider(Span::styled("│", fg(DIM))),
        tabs.inner(Margin::new(1, 0)),
    );
    if let Some(why) = &at.refused {
        let why = why.lines().collect::<Vec<_>>().join(" · ");
        let line = Span::styled(format!(" ✗ {why}"), fg(RED).add_modifier(Modifier::BOLD));
        frame.render_widget(line, refused);
    }
    questions(frame, body.inner(Margin::new(1, 0)), form);
    neon(frame, bottom, "─");
    frame.render_widget(keys(form), foot);
    popup(frame, body, form);
}

fn questions(frame: &mut Frame, area: Rect, form: &mut Form) {
    let shown = form.visible();
    let seen = shown.iter().filter(|&&i| form.fields[i].seen).count();
    let rows = shown.iter().map(|&i| {
        let f = &form.fields[i];
        let (mark, color) = if f.seen { ("✓", TEAL) } else { ("·", DIM) };
        Row::new(vec![
            Cell::from(Span::styled(mark, fg(color))),
            Cell::from(Span::styled(f.name.to_owned(), fg(SILVER))),
            Cell::from(answer(f)),
            Cell::from(Span::styled(default(f.q), fg(DIM))),
            Cell::from(Span::styled(
                format!("{:?}", f.q.kind).to_lowercase(),
                fg(DIM),
            )),
        ])
    });
    let width = shown.iter().map(|&i| form.fields[i].name.chars().count());
    let width = u16::try_from(width.max().unwrap_or(0))
        .unwrap_or(u16::MAX)
        .max(8);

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
        GENERATE,
        Focus::Generate,
        fg(YELLOW).add_modifier(Modifier::BOLD),
    );
    let wide = |s: &str| u16::try_from(s.chars().count()).unwrap_or(0);
    let buttons = wide(CANCEL) + 1 + wide(GENERATE);
    let y = area.bottom().saturating_sub(1);
    let generate_x = area.right().saturating_sub(2 + wide(GENERATE));
    let cancel_x = generate_x.saturating_sub(1 + wide(CANCEL));
    form.hits.generate = Rect::new(generate_x, y, wide(GENERATE), 1);
    form.hits.cancel = Rect::new(cancel_x, y, wide(CANCEL), 1);
    let room = usize::from(area.width.saturating_sub(buttons + 6));
    let help: String = help(form).chars().take(room).collect();

    let mut block = panel(&format!("questions · {seen}/{} seen", shown.len()), PINK);
    if !help.is_empty() {
        block = block.title_bottom(Span::styled(format!(" {help} "), fg(DIM)));
    }
    let block = block.title_bottom(
        Line::from(vec![cancel, Span::raw(" "), generate, Span::raw(" ")]).right_aligned(),
    );
    let header = Row::new(["", "QUESTION", "ANSWER", "DEFAULT", "TYPE"])
        .style(fg(YELLOW).add_modifier(Modifier::BOLD))
        .bottom_margin(1);
    let columns = [
        Constraint::Length(1),
        Constraint::Length(width),
        Constraint::Min(16),
        Constraint::Length(16),
        Constraint::Length(11),
    ];
    let selected = if form.focus == Focus::Table {
        Style::new().bg(VIOLET).add_modifier(Modifier::BOLD)
    } else {
        Style::new()
    };
    let table = Table::new(rows, columns)
        .header(header)
        .block(block)
        .column_spacing(2)
        .row_highlight_style(selected)
        .highlight_symbol(Span::styled("▌", fg(PINK)));
    frame.render_stateful_widget(table, area, &mut form.table);
    // Inside the border, under the header and its margin.
    form.hits.rows = Rect::new(
        area.x + 1,
        area.y + 3,
        area.width.saturating_sub(2),
        area.height.saturating_sub(4),
    );
}

fn keys(form: &Form) -> Line<'static> {
    let field = &form.fields[form.current()];
    let multi = field.q.kind == QuestionType::Multichoice;
    let pairs: &[(&str, &str)] = match (&form.mode, form.focus) {
        (Mode::Browse, Focus::Table) => &[
            ("↑↓", "move"),
            ("Enter", "edit"),
            ("r", "reset"),
            ("Tab", "buttons"),
            ("Ctrl-S", "generate"),
            ("Esc", "cancel"),
        ],
        (Mode::Browse, _) => &[
            ("←→", "button"),
            ("Enter", "press"),
            ("Tab", "questions"),
            ("Esc", "cancel"),
        ],
        (Mode::Edit { .. }, _) if field.q.multiline => &[("Enter", "new line"), ("Esc", "done")],
        (Mode::Edit { .. }, _) => &[("Enter", "done"), ("Esc", "cancel")],
        (Mode::Pick(_), _) if multi => &[
            ("↑↓", "move"),
            ("Space", "tick"),
            ("a", "all"),
            ("Enter", "done"),
        ],
        (Mode::Pick(_), _) => &[("↑↓", "move"), ("Enter", "pick"), ("Esc", "cancel")],
        (
            Mode::List {
                typing: Some(_), ..
            },
            _,
        ) => &[("Enter", "next item"), ("Esc", "stop typing")],
        (Mode::List { .. }, _) => &[
            ("↑↓", "move"),
            ("Enter", "edit"),
            ("a", "add"),
            ("d", "delete"),
            ("J K", "reorder"),
            ("Esc", "done"),
        ],
    };
    let mut spans = vec![Span::raw(" ")];
    for (key, what) in pairs {
        spans.push(Span::styled(*key, fg(YELLOW).add_modifier(Modifier::BOLD)));
        spans.push(Span::styled(format!(" {what}  "), fg(DIM)));
    }
    Line::from(spans)
}

fn popup(frame: &mut Frame, body: Rect, form: &Form) {
    let field = &form.fields[form.current()];
    let cursor = || Span::styled(" ", Style::new().bg(TEAL));
    let mut lines = vec![Line::styled(help(form), fg(SILVER)), Line::default()];
    let kind = match &form.mode {
        Mode::Browse => return,
        Mode::Edit { text, error } => {
            lines.extend(
                text.split('\n')
                    .map(|l| Line::styled(l.to_owned(), fg(CHROME))),
            );
            if let Some(last) = lines.last_mut() {
                last.push_span(cursor());
            }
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
                        spans.extend([number, Span::styled(buffer.clone(), fg(CHROME)), cursor()]);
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
        Mode::Pick(at) | Mode::List { at, .. } => 2 + at,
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
            .block(panel(&format!("{} · {kind}", field.name), TEAL)),
        area,
    );
}

/// The selected row's help; for a folder that holds files, what becomes of them.
fn help(form: &Form) -> String {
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
    let none = f.value.as_array().is_some_and(Vec::is_empty);
    if none || f.value.as_str() == Some("") {
        let hint = f.q.placeholder.clone().unwrap_or_else(|| "—".into());
        return Span::styled(hint, fg(DIM).add_modifier(Modifier::ITALIC));
    }
    let style = if f.q.default.as_ref() == Some(&f.value) {
        fg(CHROME)
    } else {
        // A changed answer: the one stored in the manifest.
        fg(TEAL).add_modifier(Modifier::BOLD)
    };
    Span::styled(cell_text(f.q, &f.value), style)
}

fn default(q: &Question) -> String {
    match &q.default {
        None => "—".into(),
        Some(toml::Value::String(s)) if s.is_empty() => "\"\"".into(),
        Some(toml::Value::Array(a)) if a.is_empty() => "[]".into(),
        Some(v) => cell_text(q, v),
    }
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

/// TEMPLATOR 3000 on one line, its letters spaced: chrome, then the sunset.
fn title() -> Line<'static> {
    let chrome = [
        CHROME, CHROME, CHROME, SILVER, SILVER, SILVER, DIM, DIM, DIM,
    ];
    let sunset = [YELLOW, ORANGE, ORANGE, PINK];
    let letters = "TEMPLATOR"
        .chars()
        .zip(chrome)
        .chain("3000".chars().zip(sunset));
    let mut spans = vec![Span::raw(" ")];
    for (c, color) in letters {
        let gap = if c == 'R' { "   " } else { " " };
        spans.push(Span::styled(
            format!("{c}{gap}"),
            fg(color).add_modifier(Modifier::BOLD),
        ));
    }
    Line::from(spans)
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
        let mix = |k: usize| {
            let (a, b) = (f32::from(from[k]), f32::from(to[k]));
            // Between two bytes: in 0..=255.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let c = (a + (b - a) * t).round() as u8;
            c
        };
        buf[(area.x + x, area.y)]
            .set_symbol(symbol)
            .set_fg(Color::Rgb(mix(0), mix(1), mix(2)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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

    fn screen(form: &mut Form, at: &Context) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        terminal.draw(|f| draw(f, at, form)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..20)
            .map(|y| (0..80).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect()
    }

    fn context() -> Context<'static> {
        Context {
            layers: vec!["base", "python"],
            current: 1,
            template: "python 1.2.0".into(),
            refused: None,
            folder: None,
        }
    }

    #[test]
    fn the_screen() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        let lines = screen(&mut form, &context());
        let text = lines.join("\n");
        assert!(
            lines[0].starts_with(" T E M P L A T O R   3 0 0 0"),
            "{text}"
        );
        assert!(lines[0].trim_end().ends_with("python 1.2.0"), "{text}");
        assert!(lines[2].contains("base ✓  │  python"), "{text}");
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
        assert_eq!(form.hits.rows.y, 7, "{text}");
        assert!(lines[7].contains("name"), "{text}");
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
            typing: Some("sh".into()),
        };
        let text = screen(&mut form, &context()).join("\n");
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
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        let lines = screen(&mut form, &context());
        assert!(!lines.concat().contains(char::is_control), "{lines:?}");
        let text = lines.join("\n");
        assert!(text.contains("a ]0;owned[2J b"), "{text}");
    }

    #[test]
    fn a_tiny_terminal() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        for (width, height) in [(80, 4), (10, 1), (1, 1)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|f| draw(f, &context(), &mut form)).unwrap();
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
        let text = screen(&mut form, &at).join("\n");
        assert!(text.contains("✗ n: c1 is refused · by a check"), "{text}");
        assert!(text.contains("○ c26"), "{text}");
    }
}

//! The screen's state: what the keys and the clicks change, without a terminal.

use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use ratatui::widgets::TableState;
use ratatui_textarea::{CursorMove, TextArea};
use tpl3k_core::model::{Question, QuestionType, Questions, TemplateSpec};

pub struct Field<'a> {
    pub name: &'a str,
    pub q: &'a Question,
    pub value: toml::Value,
    pub seen: bool,
}

#[derive(Debug)]
pub enum Mode<'a> {
    Browse,
    /// The text being typed, and why the last one was refused.
    Edit {
        text: TextArea<'static>,
        error: Option<String>,
    },
    /// The cursor in the choices.
    Pick(usize),
    /// The items, the cursor (`items.len()`: add one), the item being typed.
    List {
        items: Vec<String>,
        at: usize,
        typing: Option<TextArea<'static>>,
    },
    /// A table's fields, as a form of their own (#232).
    Table(Box<Form<'a>>),
    /// A list of tables: its items, the cursor (`items.len()`: add one), the item open.
    Items {
        items: Vec<toml::Value>,
        at: usize,
        open: Option<Box<Form<'a>>>,
    },
}

/// A text to type in, the cursor at its end.
pub fn editor(text: &str) -> TextArea<'static> {
    let mut editor = TextArea::new(text.split('\n').map(str::to_owned).collect());
    editor.move_cursor(CursorMove::Bottom);
    editor.move_cursor(CursorMove::End);
    editor
}

/// What was typed.
pub fn typed_text(editor: &TextArea) -> String {
    editor.lines().join("\n")
}

/// A key in a text: Ctrl-M is Enter; Ctrl-J a new line, the one every terminal sends (Alt-Enter
/// and Shift-Enter do not reach some, macOS's Terminal by default).
// ponytail: a terminal that sent its Enter as Ctrl-J would break a line instead of ending it.
fn in_text(key: KeyEvent) -> KeyEvent {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Char('m') if ctrl => KeyEvent::from(KeyCode::Enter),
        KeyCode::Char('j') if ctrl => KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT),
        _ => key,
    }
}

/// Shift or Alt with Enter: a new line in a text of several lines.
const NEW_LINE: KeyModifiers = KeyModifiers::SHIFT.union(KeyModifiers::ALT);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Focus {
    Table,
    Generate,
    Cancel,
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Open,
    Generate,
    Cancel,
}

/// The forms of the layers asked, one per tab; the one shown.
pub struct Screen<'a> {
    /// The page each form comes from (`ui::Page`), and the form.
    pub forms: Vec<(usize, Form<'a>)>,
    pub tab: usize,
    /// Where the last drawing put each form's tab.
    pub tabs: Vec<Rect>,
    /// In place of TEMPLATOR 3000.
    pub title: Option<String>,
}

impl<'a> Screen<'a> {
    /// A tab per form, also one with nothing to ask (#248); `current`: the page shown first,
    /// else the next one with a row.
    pub fn new(forms: Vec<Form<'a>>, current: usize) -> Self {
        let forms: Vec<_> = forms.into_iter().enumerate().collect();
        let tab = forms
            .iter()
            .position(|(page, form)| *page >= current && !form.visible().is_empty());
        Self {
            tab: tab.unwrap_or(0),
            tabs: Vec::new(),
            title: None,
            forms,
        }
    }

    /// Nothing to ask in any tab: no screen.
    pub fn is_empty(&self) -> bool {
        self.forms.iter().all(|(_, form)| form.visible().is_empty())
    }

    pub fn form(&mut self) -> &mut Form<'a> {
        &mut self.forms[self.tab].1
    }

    pub fn key(&mut self, key: KeyEvent) -> Outcome {
        let browse = matches!(self.form().mode, Mode::Browse);
        let n = self.forms.len();
        let tab = match key.code {
            KeyCode::BackTab | KeyCode::Char('[') if browse => (self.tab + n - 1) % n,
            KeyCode::Tab | KeyCode::Char(']') if browse => (self.tab + 1) % n,
            _ => {
                let outcome = self.form().key(key);
                return self.generate(outcome);
            }
        };
        self.form().quitting = false;
        self.tab = tab;
        Outcome::Open
    }

    pub fn mouse(&mut self, event: MouseEvent) -> Outcome {
        let at = Position::new(event.column, event.row);
        let click = event.kind == MouseEventKind::Down(MouseButton::Left);
        match self.tabs.iter().position(|tab| tab.contains(at)) {
            Some(tab) if click && matches!(self.form().mode, Mode::Browse) => {
                self.form().quitting = false;
                self.tab = tab;
            }
            _ => {
                let outcome = self.form().mouse(event);
                return self.generate(outcome);
            }
        }
        Outcome::Open
    }

    /// Generate from a tab: when every tab's answers pass, else the first refused is shown.
    fn generate(&mut self, outcome: Outcome) -> Outcome {
        if outcome != Outcome::Generate {
            return outcome;
        }
        for tab in 0..self.forms.len() {
            if self.forms[tab].1.generate() == Outcome::Open {
                self.tab = tab;
                return Outcome::Open;
            }
        }
        Outcome::Generate
    }

    /// A text pasted (bracketed paste): typed in the open text, if any.
    pub fn paste(&mut self, text: &str) {
        self.form().paste(text);
    }
}

/// Where the last drawing put what a click can hit.
#[derive(Default)]
pub struct Hits {
    pub rows: Rect,
    pub cancel: Rect,
    pub generate: Rect,
}

pub struct Form<'a> {
    pub fields: Vec<Field<'a>>,
    /// The first field is the project's folder, not a question of the template.
    folder: bool,
    questions: &'a Questions,
    given: &'a toml::Table,
    pub table: TableState,
    pub focus: Focus,
    pub mode: Mode<'a>,
    pub hits: Hits,
    /// Esc pressed once in the table: a second one quits, any other key stays.
    pub quitting: bool,
    /// The value of the row when its popup opened: Esc puts it back.
    before: toml::Value,
}

// For a test's message: a table's form is not shown.
impl std::fmt::Debug for Form<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("Form").finish_non_exhaustive()
    }
}

impl<'a> Form<'a> {
    /// The questions not given yet, each filled in with its answer of a screen before (`typed`)
    /// or its default. A `table` without fields is never asked. `folder`: a new project's
    /// folder, first.
    pub fn new(
        spec: &'a TemplateSpec,
        given: &'a toml::Table,
        typed: &toml::Table,
        folder: Option<&'a Question>,
    ) -> Self {
        Self::of(&spec.questions, given, typed, folder)
    }

    /// The form of a table's fields, filled in with `value`'s (a table), else their defaults.
    fn fields(q: &'a Question, value: Option<&toml::Value>) -> Box<Self> {
        static NONE: std::sync::LazyLock<toml::Table> = std::sync::LazyLock::new(toml::Table::new);
        let typed = value.and_then(toml::Value::as_table).unwrap_or(&NONE);
        Box::new(Self::of(&q.fields, &NONE, typed, None))
    }

    fn of(
        questions: &'a Questions,
        given: &'a toml::Table,
        typed: &toml::Table,
        folder: Option<&'a Question>,
    ) -> Self {
        let folder_field = folder.map(|q| Field {
            name: "folder",
            q,
            value: q.default.clone().unwrap_or_else(|| empty(q)),
            seen: false,
        });
        let fields = folder_field
            .into_iter()
            .chain(
                questions
                    .iter()
                    .filter(|(name, q)| !given.contains_key(*name) && !q.is_free_table())
                    .map(|(name, q)| Field {
                        name,
                        q,
                        value: typed
                            .get(name.as_str())
                            .or(q.default.as_ref())
                            .cloned()
                            .unwrap_or_else(|| empty(q)),
                        seen: typed.contains_key(name.as_str()),
                    }),
            )
            .collect();
        let mut form = Self {
            fields,
            folder: folder.is_some(),
            questions,
            given,
            table: TableState::default().with_selected(Some(0)),
            focus: Focus::Table,
            mode: Mode::Browse,
            hits: Hits::default(),
            quitting: false,
            before: toml::Value::Boolean(false),
        };
        form.settle();
        // Nothing to ask: the buttons have the focus.
        if form.visible().is_empty() {
            form.focus = Focus::Generate;
        }
        form
    }

    /// The fields whose `when` holds, with the answers before them, as a sync resolves them
    /// (`resolve::resolve_answers`): a hidden question's default, a given answer in its turn.
    pub fn visible(&self) -> Vec<usize> {
        let mut answers = toml::Table::new();
        let first = usize::from(self.folder);
        let mut shown: Vec<usize> = (0..first).collect();
        for (name, q) in self.questions {
            let field = self.fields[first..].iter().position(|f| f.name == name);
            let field = field.map(|i| i + first);
            // A `when` that fails is the sync's error to tell: shown here.
            let on = q.when.as_ref().is_none_or(|when| {
                let at = format!("questions.{name}");
                tpl3k_core::render::condition(when, &answers, &at).unwrap_or(true)
            });
            let value = match (on, field) {
                (false, _) => q.default.clone(),
                (true, Some(i)) => {
                    shown.push(i);
                    Some(self.fields[i].value.clone())
                }
                (true, None) => self.given.get(name).cloned().or_else(|| q.default.clone()),
            };
            // As a sync sees it (`resolve_answers`): `"0.5"` from an `--answer` is a number.
            if let Some(value) = value {
                answers.insert(name.clone(), tpl3k_core::resolve::normalize(q, value));
            }
        }
        shown
    }

    /// Generate, when every answer shown passes the checks of a sync; else the first refused
    /// row is selected, its text open with why.
    fn generate(&mut self) -> Outcome {
        for (row, i) in self.visible().into_iter().enumerate() {
            let f = &self.fields[i];
            if let Err(why) = check(f, self.is_folder(i), &f.value) {
                self.table.select(Some(row));
                self.focus = Focus::Table;
                let (q, value) = (f.q, f.value.clone());
                self.before = value.clone();
                match q.kind {
                    QuestionType::String | QuestionType::Int | QuestionType::Float => {
                        self.mode = Mode::Edit {
                            text: editor(&plain(&value)),
                            error: Some(why),
                        };
                    }
                    // Its fields open, the refused one with why.
                    QuestionType::Table if !q.fields.is_empty() => {
                        let mut form = Form::fields(q, Some(&value));
                        form.generate();
                        self.mode = Mode::Table(form);
                    }
                    QuestionType::List if !q.fields.is_empty() => {
                        let items = value.as_array().cloned().unwrap_or_default();
                        let mut refused = items.iter().enumerate().filter_map(|(at, item)| {
                            let mut form = Form::fields(q, Some(item));
                            (form.generate() == Outcome::Open).then_some((at, form))
                        });
                        let (at, open) = refused.next().map_or((0, None), |(at, f)| (at, Some(f)));
                        self.mode = Mode::Items { items, at, open };
                    }
                    _ => {}
                }
                return Outcome::Open;
            }
        }
        Outcome::Generate
    }

    /// The answers of the fields shown.
    pub fn answers(&self) -> toml::Table {
        self.visible()
            .into_iter()
            .filter(|&i| !self.is_folder(i))
            .map(|i| (self.fields[i].name.to_owned(), self.fields[i].value.clone()))
            .collect()
    }

    pub fn is_folder(&self, field: usize) -> bool {
        self.folder && field == 0
    }

    /// The folder of the first row, when there is one.
    pub fn folder(&self) -> Option<String> {
        self.folder.then(|| plain(&self.fields[0].value))
    }

    /// The field of the selected row.
    pub fn current(&self) -> usize {
        self.visible()[self.table.selected().unwrap_or(0)]
    }

    /// The selected row stays in the rows shown (a `when` may hide some), and is seen.
    fn settle(&mut self) {
        let rows = self.visible().len();
        if rows == 0 {
            return;
        }
        let row = self.table.selected().unwrap_or(0).min(rows - 1);
        self.table.select(Some(row));
        let i = self.current();
        self.fields[i].seen = true;
    }

    pub fn key(&mut self, key: KeyEvent) -> Outcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            return Outcome::Cancel;
        }
        // A text, or a table's form: their own Ctrl keys (word moves, undo, Ctrl-S done).
        let typing = matches!(
            self.mode,
            Mode::Edit { .. }
                | Mode::Table(_)
                | Mode::Items { open: Some(_), .. }
                | Mode::List {
                    typing: Some(_),
                    ..
                }
        );
        let quitting = std::mem::take(&mut self.quitting);
        let outcome = match self.mode {
            Mode::Browse => self.browse(key.code, ctrl, quitting),
            // A Ctrl key does nothing in a popup, but in a text (word moves, undo).
            _ if ctrl && !typing => Outcome::Open,
            _ => {
                self.popup(key, quitting);
                Outcome::Open
            }
        };
        self.settle();
        outcome
    }

    pub fn mouse(&mut self, event: MouseEvent) -> Outcome {
        // A table's form: its rows, and its buttons as Tab and Esc.
        if let Mode::Table(form)
        | Mode::Items {
            open: Some(form), ..
        } = &mut self.mode
        {
            let at = Position::new(event.column, event.row);
            let click = event.kind == MouseEventKind::Down(MouseButton::Left);
            let browse = matches!(form.mode, Mode::Browse);
            let code = match () {
                () if click && browse && form.hits.generate.contains(at) => KeyCode::Tab,
                () if click && browse && form.hits.cancel.contains(at) => KeyCode::Esc,
                // Its buttons are taken above: a row or a scroll.
                () => {
                    form.mouse(event);
                    return Outcome::Open;
                }
            };
            return self.key(KeyEvent::from(code));
        }
        if !matches!(self.mode, Mode::Browse) {
            return Outcome::Open;
        }
        if matches!(event.kind, MouseEventKind::Down(_)) {
            self.quitting = false;
        }
        let at = Position::new(event.column, event.row);
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) if self.hits.cancel.contains(at) => {
                return Outcome::Cancel;
            }
            MouseEventKind::Down(MouseButton::Left) if self.hits.generate.contains(at) => {
                return self.generate();
            }
            MouseEventKind::Down(MouseButton::Left) if self.hits.rows.contains(at) => {
                let row = self.table.offset() + usize::from(at.y - self.hits.rows.y);
                if row < self.visible().len() {
                    self.table.select(Some(row));
                    self.focus = Focus::Table;
                }
            }
            MouseEventKind::ScrollUp => self.table.select_previous(),
            MouseEventKind::ScrollDown => self.table.select_next(),
            _ => {}
        }
        self.settle();
        Outcome::Open
    }

    /// `quitting`: Esc was the key before.
    fn browse(&mut self, code: KeyCode, ctrl: bool, quitting: bool) -> Outcome {
        match (self.focus, code) {
            (_, KeyCode::Char('s')) if ctrl => return self.generate(),
            // Esc never quits at once: one more is asked, the answers would be lost.
            (_, KeyCode::Esc) if quitting => return Outcome::Cancel,
            (_, KeyCode::Esc) => self.quitting = true,
            (Focus::Generate | Focus::Cancel, KeyCode::Left | KeyCode::Right) => {
                self.focus = if self.focus == Focus::Cancel {
                    Focus::Generate
                } else {
                    Focus::Cancel
                };
            }
            (Focus::Generate, KeyCode::Enter | KeyCode::Char(' ')) => return self.generate(),
            (Focus::Cancel, KeyCode::Enter | KeyCode::Char(' ')) => return Outcome::Cancel,
            (Focus::Generate | Focus::Cancel, KeyCode::Up) if !self.visible().is_empty() => {
                self.focus = Focus::Table;
            }
            (Focus::Table, KeyCode::Up | KeyCode::Char('k')) => self.table.select_previous(),
            (Focus::Table, KeyCode::Down | KeyCode::Char('j')) => {
                let last = self.visible().len() - 1;
                let row = self.table.selected().unwrap_or(0);
                // Past the last row, the buttons.
                if row == last {
                    self.focus = Focus::Generate;
                }
                self.table.select(Some((row + 1).min(last)));
            }
            (Focus::Table, code) => self.change(code),
            _ => {}
        }
        Outcome::Open
    }

    /// A key on the selected row: change its value, or open its popup.
    fn change(&mut self, code: KeyCode) {
        let i = self.current();
        let f = &mut self.fields[i];
        self.before = f.value.clone();
        let position = |v: &toml::Value| f.q.choices.iter().position(|c| c == v).unwrap_or(0);
        match (&f.q.kind, code) {
            (_, KeyCode::Char('r')) => f.value = f.q.default.clone().unwrap_or_else(|| empty(f.q)),
            (
                QuestionType::Bool,
                KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right,
            ) => {
                f.value = (!f.value.as_bool().unwrap_or(false)).into();
            }
            (QuestionType::Choice, KeyCode::Left | KeyCode::Right) => {
                let n = f.q.choices.len();
                let now = position(&f.value);
                let next = if code == KeyCode::Left {
                    now + n - 1
                } else {
                    now + 1
                };
                f.value = f.q.choices[next % n].clone();
            }
            (QuestionType::Choice, KeyCode::Enter | KeyCode::Char(' ')) => {
                self.mode = Mode::Pick(position(&f.value));
            }
            (QuestionType::Multichoice, KeyCode::Enter | KeyCode::Char(' ')) => {
                self.mode = Mode::Pick(0);
            }
            (QuestionType::Table, KeyCode::Enter) => {
                self.mode = Mode::Table(Form::fields(f.q, Some(&f.value)));
            }
            (QuestionType::List, KeyCode::Enter) if !f.q.fields.is_empty() => {
                self.mode = Mode::Items {
                    items: f.value.as_array().cloned().unwrap_or_default(),
                    at: 0,
                    open: None,
                };
            }
            (QuestionType::List, KeyCode::Enter) => {
                let items = f.value.as_array().map(|a| a.iter().map(plain).collect());
                self.mode = Mode::List {
                    items: items.unwrap_or_default(),
                    at: 0,
                    typing: None,
                };
            }
            (QuestionType::String | QuestionType::Int | QuestionType::Float, KeyCode::Enter) => {
                self.mode = Mode::Edit {
                    text: editor(&plain(&f.value)),
                    error: None,
                };
            }
            _ => {}
        }
    }

    /// A text pasted in the open text, on one line when it takes one.
    fn paste(&mut self, pasted: &str) {
        let multiline = self.fields[self.current()].q.multiline;
        // No control character in an answer: a terminal would obey it once printed.
        let pasted: String = pasted
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .chars()
            .filter(|&c| c == '\n' || !c.is_control())
            .collect();
        match &mut self.mode {
            Mode::Table(form)
            | Mode::Items {
                open: Some(form), ..
            } => form.paste(&pasted),
            Mode::Edit { text, .. } if multiline => drop(text.insert_str(pasted)),
            Mode::Edit { text, .. }
            | Mode::List {
                typing: Some(text), ..
            } => drop(text.insert_str(pasted.replace('\n', " "))),
            _ => {}
        }
    }

    /// A key in the open popup.
    /// `quitting`: Esc was the key before.
    fn popup(&mut self, key: KeyEvent, quitting: bool) {
        let key = in_text(key);
        let code = key.code;
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let i = self.current();
        let folder = self.is_folder(i);
        let f = &mut self.fields[i];
        match &mut self.mode {
            Mode::Browse => {}
            Mode::Edit { text, error } => match code {
                KeyCode::Esc => self.mode = Mode::Browse,
                // Shift-Enter (where the terminal tells it) or Alt-Enter: a new line.
                KeyCode::Enter if f.q.multiline && key.modifiers.intersects(NEW_LINE) => {
                    text.insert_newline();
                }
                KeyCode::Enter => match parse(f, folder, &typed_text(text)) {
                    Ok(value) => {
                        f.value = value;
                        self.mode = Mode::Browse;
                    }
                    Err(why) => *error = Some(why),
                },
                // A Tab breaks no text of one line.
                KeyCode::Tab if !f.q.multiline => {}
                _ => drop(text.input(key)),
            },
            Mode::Pick(at) => {
                let n = f.q.choices.len();
                let multi = f.q.kind == QuestionType::Multichoice;
                match code {
                    KeyCode::Up | KeyCode::Char('k') => *at = (*at + n - 1) % n,
                    KeyCode::Down | KeyCode::Char('j') => *at = (*at + 1) % n,
                    KeyCode::Char(' ') if multi => {
                        let choice = &f.q.choices[*at];
                        let mut items = f.value.as_array().cloned().unwrap_or_default();
                        match items.iter().position(|v| v == choice) {
                            Some(p) => drop(items.remove(p)),
                            None => items.push(choice.clone()),
                        }
                        // In the choices' order.
                        items.sort_by_key(|v| f.q.choices.iter().position(|c| c == v));
                        f.value = toml::Value::Array(items);
                    }
                    KeyCode::Char('a') if multi => {
                        f.value = toml::Value::Array(f.q.choices.clone());
                    }
                    KeyCode::Enter if !multi => {
                        f.value = f.q.choices[*at].clone();
                        self.mode = Mode::Browse;
                    }
                    KeyCode::Enter => self.mode = Mode::Browse,
                    KeyCode::Esc => {
                        f.value = self.before.clone();
                        self.mode = Mode::Browse;
                    }
                    _ => {}
                }
            }
            Mode::List { items, at, typing } => match (typing.take(), code) {
                (Some(buffer), KeyCode::Enter) => {
                    let item = typed_text(&buffer).trim().to_owned();
                    let adding = *at == items.len();
                    let typed = !item.is_empty();
                    match (adding, typed) {
                        (false, false) => drop(items.remove(*at)),
                        (false, true) => items[*at] = item,
                        (true, false) => {}
                        (true, true) => {
                            items.push(item);
                            *at += 1;
                        }
                    }
                    // A new item opens the next one: a list is typed line by line.
                    *typing = (adding && typed).then(|| editor(""));
                }
                (Some(_), KeyCode::Esc) => {}
                (Some(mut buffer), _) => {
                    if code != KeyCode::Tab {
                        buffer.input(key);
                    }
                    *typing = Some(buffer);
                }
                (None, _) if walk(items, at, code, alt) => {}
                (None, KeyCode::Char('a')) => {
                    *at = items.len();
                    *typing = Some(editor(""));
                }
                (None, KeyCode::Enter) => {
                    // An item is typed on one line.
                    let item = items
                        .get(*at)
                        .map_or(String::new(), |i| i.replace('\n', " "));
                    *typing = Some(editor(&item));
                }
                (None, KeyCode::Tab) => {
                    f.value = toml::Value::Array(items.drain(..).map(Into::into).collect());
                    self.mode = Mode::Browse;
                }
                // The list as it was; changed, a second Esc (an item typed is not lost by one key).
                (None, KeyCode::Esc) => {
                    let before = self
                        .before
                        .as_array()
                        .map(|a| a.iter().map(plain).collect());
                    if quitting || before.as_ref() == Some(items) {
                        self.mode = Mode::Browse;
                    } else {
                        self.quitting = true;
                    }
                }
                (None, _) => {}
            },
            Mode::Table(form) => match done(form, key) {
                Some(Some(value)) => {
                    f.value = value;
                    self.mode = Mode::Browse;
                }
                Some(None) => self.mode = Mode::Browse,
                None => {}
            },
            Mode::Items { items, at, open } => match open {
                Some(form) => {
                    match done(form, key) {
                        Some(Some(item)) if *at == items.len() => items.push(item),
                        Some(Some(item)) => items[*at] = item,
                        Some(None) => {}
                        None => return,
                    }
                    *open = None;
                }
                None => match code {
                    _ if walk(items, at, code, alt) => {}
                    KeyCode::Char('a') => {
                        *at = items.len();
                        *open = Some(Form::fields(f.q, None));
                    }
                    KeyCode::Enter => *open = Some(Form::fields(f.q, items.get(*at))),
                    KeyCode::Tab => {
                        f.value = toml::Value::Array(std::mem::take(items));
                        self.mode = Mode::Browse;
                    }
                    // As a list: changed, a second Esc.
                    KeyCode::Esc => {
                        if quitting || self.before.as_array() == Some(items) {
                            self.mode = Mode::Browse;
                        } else {
                            self.quitting = true;
                        }
                    }
                    _ => {}
                },
            },
        }
    }
}

/// A key on a list's items: ↑↓ moves the cursor (to `items.len()`, add one), Alt-↑↓ (or K, J)
/// the item, `d` deletes it; `false` for another key.
fn walk<T>(items: &mut Vec<T>, at: &mut usize, code: KeyCode, alt: bool) -> bool {
    let on = *at < items.len();
    match code {
        KeyCode::Up if alt && *at > 0 && on => items.swap(*at, *at - 1),
        KeyCode::Char('K') if *at > 0 && on => items.swap(*at, *at - 1),
        KeyCode::Down if alt && *at + 1 < items.len() => items.swap(*at, *at + 1),
        KeyCode::Char('J') if *at + 1 < items.len() => items.swap(*at, *at + 1),
        KeyCode::Char('d') | KeyCode::Delete if on => {
            items.remove(*at);
            return true;
        }
        KeyCode::Up | KeyCode::Char('k') if !alt => {}
        KeyCode::Down | KeyCode::Char('j') if !alt => {}
        _ => return false,
    }
    // The cursor follows its item, or moves.
    *at = match code {
        KeyCode::Up | KeyCode::Char('K' | 'k') => at.saturating_sub(1),
        _ => (*at + 1).min(items.len()),
    };
    true
}

/// A key in a table's form: `Some(Some(table))` when done (Tab, Ctrl-S, its Done button) and
/// its answers pass, `Some(None)` cancelled (Esc, its Cancel button), `None` still open.
fn done(form: &mut Form, key: KeyEvent) -> Option<Option<toml::Value>> {
    let browse = matches!(form.mode, Mode::Browse);
    let outcome = match key.code {
        KeyCode::Esc if browse => Outcome::Cancel,
        KeyCode::Tab if browse => form.generate(),
        _ => form.key(key),
    };
    match outcome {
        Outcome::Open => None,
        Outcome::Cancel => Some(None),
        Outcome::Generate => Some(Some(toml::Value::Table(form.answers()))),
    }
}

fn empty(q: &Question) -> toml::Value {
    match q.kind {
        QuestionType::String => "".into(),
        QuestionType::Int => 0.into(),
        QuestionType::Float => 0.0.into(),
        QuestionType::Bool => false.into(),
        QuestionType::Choice => q.choices[0].clone(),
        QuestionType::Multichoice | QuestionType::List => toml::Value::Array(vec![]),
        QuestionType::Table => toml::Value::Table(toml::Table::new()),
    }
}

pub fn plain(v: &toml::Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}

/// A typed text as an answer, checked as a sync checks it (`validate`).
fn parse(f: &Field, folder: bool, text: &str) -> Result<toml::Value, String> {
    let value = match f.q.kind {
        QuestionType::Int => {
            let n = text.trim().parse::<i64>();
            n.map_err(|_| format!("{:?} is not a whole number", text.trim()))?
                .into()
        }
        QuestionType::Float => {
            let n = text.trim().parse::<f64>().ok().filter(|n| n.is_finite());
            n.ok_or_else(|| format!("{:?} is not a number", text.trim()))?
                .into()
        }
        _ => text.into(),
    };
    check(f, folder, &value)?;
    Ok(value)
}

/// What a sync would refuse: a question's checks (`validate`), or a folder that already holds a
/// project.
fn check(f: &Field, folder: bool, value: &toml::Value) -> Result<(), String> {
    if !folder {
        // `"0.5"` from an `--answer` as a sync takes it.
        let value = tpl3k_core::resolve::normalize(f.q, value.clone());
        return tpl3k_core::resolve::check(f.name, f.q, &value).map_err(|e| e.to_string());
    }
    let path = plain(value);
    let dir = std::path::Path::new(&path);
    if path.trim().is_empty() {
        return Err("a folder is needed: `.` for this one".into());
    }
    // The shell expands `~` in `--project`; here it would be a folder named `~`.
    if path.starts_with('~') {
        return Err("`~` is not expanded here: write the whole path".into());
    }
    if dir.exists() && !dir.is_dir() {
        return Err(format!("{path} is a file"));
    }
    if dir.join(crate::sync::MANIFEST).exists() {
        return Err(format!("{path} already holds a tpl3k project"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::{KeyEventKind, KeyEventState};

    const SPEC: &str = r#"
[template]
name = "t"

[questions.name]
type = "string"
default = "app"
validate = "^[a-z]+$"

[questions.size]
type = "int"
default = 1

[questions.docs]
type = "bool"
default = false

[questions.docs_title]
type = "string"
default = "Docs"
when = "{{ docs }}"

[questions.python]
type = "choice"
choices = ["3.12", "3.13", "3.14"]
default = "3.12"

[questions.rules]
type = "multichoice"
choices = ["E", "F", "I"]
default = []

[questions.keywords]
type = "list"
default = []

[questions.extra]
type = "table"
default = {}
"#;

    fn press(form: &mut Form, codes: &[KeyCode]) -> Outcome {
        let mut outcome = Outcome::Open;
        for &code in codes {
            let event = KeyEvent {
                code,
                modifiers: KeyModifiers::NONE,
                kind: KeyEventKind::Press,
                state: KeyEventState::NONE,
            };
            outcome = form.key(event);
        }
        outcome
    }

    fn typed(text: &str) -> Vec<KeyCode> {
        text.chars().map(KeyCode::Char).collect()
    }

    fn row(form: &mut Form, name: &str) {
        let at = form
            .visible()
            .iter()
            .position(|&i| form.fields[i].name == name);
        form.table.select(at);
    }

    #[test]
    fn defaults_filled_in_given_and_tables_left_out() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::toml! { size = 3 };
        let form = Form::new(&spec, &given, &toml::Table::new(), None);
        let names: Vec<&str> = form.fields.iter().map(|f| f.name).collect();
        assert_eq!(
            names,
            ["name", "docs", "docs_title", "python", "rules", "keywords"]
        );
        // `docs_title` is hidden while `docs` is false.
        let answers = form.answers();
        assert_eq!(answers.get("name"), Some(&"app".into()));
        assert!(!answers.contains_key("docs_title"));
        assert!(form.fields[0].seen && !form.fields[1].seen);
    }

    #[test]
    fn a_toggle_shows_the_question_it_enables() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        row(&mut form, "docs");
        press(&mut form, &[KeyCode::Char(' ')]);
        assert_eq!(form.answers().get("docs_title"), Some(&"Docs".into()));
        press(&mut form, &[KeyCode::Down]);
        assert_eq!(form.fields[form.current()].name, "docs_title");
        assert!(form.fields[form.current()].seen);
    }

    #[test]
    fn a_text_is_checked_in_its_popup() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        let mut keys = vec![
            KeyCode::Enter,
            KeyCode::Backspace,
            KeyCode::Backspace,
            KeyCode::Backspace,
        ];
        keys.extend(typed("My"));
        keys.push(KeyCode::Enter);
        press(&mut form, &keys);
        let Mode::Edit {
            error: Some(why), ..
        } = &form.mode
        else {
            panic!("refused: {:?}", form.mode);
        };
        assert!(why.contains("does not match"), "{why}");
        press(&mut form, &[KeyCode::Backspace, KeyCode::Backspace]);
        press(&mut form, &typed("shop"));
        press(&mut form, &[KeyCode::Enter]);
        assert!(matches!(form.mode, Mode::Browse));
        assert_eq!(form.answers().get("name"), Some(&"shop".into()));
        // Esc leaves a one-line text as it was.
        press(
            &mut form,
            &[KeyCode::Enter, KeyCode::Char('x'), KeyCode::Esc],
        );
        assert_eq!(form.answers().get("name"), Some(&"shop".into()));
    }

    #[test]
    fn an_int_refuses_a_word() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        row(&mut form, "size");
        press(
            &mut form,
            &[
                KeyCode::Enter,
                KeyCode::Backspace,
                KeyCode::Char('x'),
                KeyCode::Enter,
            ],
        );
        assert!(
            matches!(&form.mode, Mode::Edit { error: Some(why), .. } if why.contains("whole number"))
        );
        press(
            &mut form,
            &[KeyCode::Backspace, KeyCode::Char('8'), KeyCode::Enter],
        );
        assert_eq!(form.answers().get("size"), Some(&8.into()));
    }

    #[test]
    fn a_table_and_a_list_of_tables_in_their_popups() {
        let spec = r#"
[template]
name = "t"
[questions.db]
type = "table"
[questions.db.fields.host]
type = "string"
default = "localhost"
[questions.db.fields.port]
type = "int"
default = 5432
[questions.services]
type = "list"
default = []
[questions.services.fields.name]
type = "string"
validate = "^[a-z]+$"
"#;
        let spec = TemplateSpec::parse(spec).unwrap();
        let given = toml::Table::new();
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        // The table's fields, its own table: the port changed, Tab done.
        press(&mut form, &[KeyCode::Enter, KeyCode::Down, KeyCode::Enter]);
        press(&mut form, &[KeyCode::Backspace; 4]);
        press(&mut form, &typed("6543"));
        press(&mut form, &[KeyCode::Enter, KeyCode::Tab]);
        let db = form.answers()["db"].clone();
        assert_eq!(db["port"].as_integer(), Some(6543));
        assert_eq!(db["host"].as_str(), Some("localhost"));
        // Esc leaves it as it was.
        press(
            &mut form,
            &[KeyCode::Enter, KeyCode::Char('r'), KeyCode::Esc],
        );
        assert!(matches!(form.mode, Mode::Browse));
        assert_eq!(form.answers()["db"], db);
        // A list of tables: `a` opens an item's fields; a field without answer is refused.
        row(&mut form, "services");
        press(
            &mut form,
            &[KeyCode::Enter, KeyCode::Char('a'), KeyCode::Tab],
        );
        assert!(matches!(&form.mode, Mode::Items { open: Some(item), .. }
            if matches!(&item.mode, Mode::Edit { error: Some(_), .. })));
        press(&mut form, &typed("web"));
        press(&mut form, &[KeyCode::Enter, KeyCode::Tab]);
        press(&mut form, &[KeyCode::Char('a')]);
        press(&mut form, &[KeyCode::Enter]);
        press(&mut form, &typed("db"));
        press(&mut form, &[KeyCode::Enter, KeyCode::Tab]);
        // The cursor on the item added: moved up, then done.
        press(&mut form, &[KeyCode::Char('K'), KeyCode::Tab]);
        let names: Vec<_> = form.answers()["services"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["db", "web"]);
        assert_eq!(form.generate(), Outcome::Generate);
        // A refused item: Generate opens it, its field with why.
        let bad = toml::Value::Array(vec![
            "name = \"Bad\"".parse::<toml::Table>().unwrap().into(),
        ]);
        form.fields[1].value = bad;
        assert_eq!(form.generate(), Outcome::Open);
        assert!(matches!(&form.mode, Mode::Items { open: Some(item), .. }
            if matches!(&item.mode, Mode::Edit { error: Some(_), .. })));
    }

    #[test]
    fn a_float_refuses_a_word() {
        let spec = "[template]\nname = \"t\"\n[questions.ratio]\ntype = \"float\"\ndefault = 1\n";
        let spec = TemplateSpec::parse(spec).unwrap();
        let given = toml::Table::new();
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        // Its whole-number default passes as it is.
        assert_eq!(form.generate(), Outcome::Generate);
        press(
            &mut form,
            &[KeyCode::Enter, KeyCode::Char('x'), KeyCode::Enter],
        );
        assert!(
            matches!(&form.mode, Mode::Edit { error: Some(why), .. } if why.contains("not a number"))
        );
        press(&mut form, &[KeyCode::Backspace; 4]);
        press(&mut form, &typed("0.5"));
        press(&mut form, &[KeyCode::Enter]);
        assert_eq!(form.answers().get("ratio"), Some(&0.5.into()));
    }

    #[test]
    fn choices_and_reset() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        row(&mut form, "python");
        press(&mut form, &[KeyCode::Left]);
        assert_eq!(form.answers().get("python"), Some(&"3.14".into()));
        press(
            &mut form,
            &[KeyCode::Enter, KeyCode::Down, KeyCode::Down, KeyCode::Enter],
        );
        assert_eq!(form.answers().get("python"), Some(&"3.13".into()));
        press(&mut form, &[KeyCode::Char('r')]);
        assert_eq!(form.answers().get("python"), Some(&"3.12".into()));
    }

    #[test]
    fn several_choices_stay_in_their_order() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        row(&mut form, "rules");
        let keys = [
            KeyCode::Enter,
            KeyCode::Down,
            KeyCode::Down,
            KeyCode::Char(' '),
        ];
        press(&mut form, &keys);
        press(
            &mut form,
            &[KeyCode::Up, KeyCode::Up, KeyCode::Char(' '), KeyCode::Enter],
        );
        let rules = toml::Value::Array(vec!["E".into(), "I".into()]);
        assert_eq!(form.answers().get("rules"), Some(&rules));
        press(
            &mut form,
            &[KeyCode::Enter, KeyCode::Char('a'), KeyCode::Enter],
        );
        assert_eq!(form.answers()["rules"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn a_list_typed_item_by_item() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        row(&mut form, "keywords");
        press(&mut form, &[KeyCode::Enter, KeyCode::Char('a')]);
        for item in ["web", "shop", "api, v2"] {
            press(&mut form, &typed(item));
            press(&mut form, &[KeyCode::Enter]);
        }
        // An empty line ends the typing; Alt-↑ moves the last item up, d deletes the first.
        press(&mut form, &[KeyCode::Enter, KeyCode::Up]);
        form.key(KeyEvent::new(KeyCode::Up, KeyModifiers::ALT));
        press(&mut form, &[KeyCode::Up, KeyCode::Char('d'), KeyCode::Tab]);
        let items = toml::Value::Array(vec!["api, v2".into(), "shop".into()]);
        assert_eq!(form.answers().get("keywords"), Some(&items));
        assert!(matches!(form.mode, Mode::Browse));
        // Esc leaves the list as it was, a changed one after a second Esc; J, as Alt-↓, moves an
        // item down.
        press(
            &mut form,
            &[KeyCode::Enter, KeyCode::Char('d'), KeyCode::Esc],
        );
        assert!(form.quitting && matches!(form.mode, Mode::List { .. }));
        press(&mut form, &[KeyCode::Esc]);
        assert!(matches!(form.mode, Mode::Browse));
        assert_eq!(form.answers().get("keywords"), Some(&items));
        press(&mut form, &[KeyCode::Enter, KeyCode::Esc]);
        assert!(matches!(form.mode, Mode::Browse));
        press(
            &mut form,
            &[KeyCode::Enter, KeyCode::Char('J'), KeyCode::Tab],
        );
        let swapped = toml::Value::Array(vec!["shop".into(), "api, v2".into()]);
        assert_eq!(form.answers().get("keywords"), Some(&swapped));
    }

    #[test]
    fn esc_cancels_every_popup_and_enter_confirms() {
        let spec = "[template]\nname = \"t\"\n[questions.notes]\ntype = \"string\"\n\
                    multiline = true\ndefault = \"a\"\n[questions.rules]\ntype = \"multichoice\"\n\
                    choices = [\"E\", \"F\"]\ndefault = []\n";
        let spec = TemplateSpec::parse(spec).unwrap();
        let given = toml::Table::new();
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        // A text of several lines: Alt-Enter and Shift-Enter break the line, Enter ends it.
        press(&mut form, &[KeyCode::Enter, KeyCode::Char('b')]);
        form.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT));
        press(&mut form, &[KeyCode::Char('c')]);
        form.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        press(&mut form, &[KeyCode::Char('d')]);
        // Ctrl-J too, which every terminal sends.
        form.key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL));
        press(&mut form, &[KeyCode::Char('e'), KeyCode::Enter]);
        assert!(matches!(form.mode, Mode::Browse));
        assert_eq!(form.answers().get("notes"), Some(&"ab\nc\nd\ne".into()));
        // Esc drops what was typed.
        press(
            &mut form,
            &[KeyCode::Enter, KeyCode::Char('x'), KeyCode::Esc],
        );
        assert_eq!(form.answers().get("notes"), Some(&"ab\nc\nd\ne".into()));
        // Ticks undone by Esc, kept by Enter.
        row(&mut form, "rules");
        press(
            &mut form,
            &[KeyCode::Enter, KeyCode::Char(' '), KeyCode::Esc],
        );
        let none = toml::Value::Array(Vec::new());
        assert_eq!(form.answers().get("rules"), Some(&none));
        press(
            &mut form,
            &[KeyCode::Enter, KeyCode::Char(' '), KeyCode::Enter],
        );
        let ticked = toml::Value::Array(vec!["E".into()]);
        assert_eq!(form.answers().get("rules"), Some(&ticked));
    }

    #[test]
    fn the_buttons_below_the_rows_and_esc_twice_to_quit() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        // ↓ past the last row: the buttons.
        press(&mut form, &[KeyCode::Down; 12]);
        assert_eq!(form.focus, Focus::Generate);
        assert_eq!(
            press(&mut form, &[KeyCode::Right, KeyCode::Enter]),
            Outcome::Cancel
        );
        assert_eq!(press(&mut form, &[KeyCode::Up]), Outcome::Open);
        assert_eq!(form.focus, Focus::Table);
        assert_eq!(
            press(&mut form, &[KeyCode::Down, KeyCode::Enter]),
            Outcome::Generate
        );
        // One Esc asks; another key stays; two quit.
        assert_eq!(press(&mut form, &[KeyCode::Esc]), Outcome::Open);
        assert!(form.quitting);
        assert_eq!(
            press(&mut form, &[KeyCode::Up, KeyCode::Esc]),
            Outcome::Open
        );
        assert_eq!(press(&mut form, &[KeyCode::Esc]), Outcome::Cancel);
    }

    #[test]
    fn clicks_on_a_row_and_a_button() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        form.hits = Hits {
            rows: Rect::new(2, 5, 60, 10),
            cancel: Rect::new(40, 20, 10, 1),
            generate: Rect::new(52, 20, 12, 1),
        };
        let click = |column, row| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(form.mouse(click(10, 7)), Outcome::Open);
        assert_eq!(form.fields[form.current()].name, "docs");
        assert!(form.fields[form.current()].seen);
        // Below the last row: nothing.
        form.mouse(click(10, 14));
        assert_eq!(form.fields[form.current()].name, "docs");
        assert_eq!(form.mouse(click(45, 20)), Outcome::Cancel);
        assert_eq!(form.mouse(click(53, 20)), Outcome::Generate);
    }

    #[test]
    fn generate_refuses_an_answer_a_sync_would_refuse() {
        let spec = "[template]\nname = \"t\"\n[questions.a]\ntype = \"bool\"\ndefault = true\n\
                    [questions.slug]\ntype = \"string\"\nvalidate = \"^[a-z]+$\"\n";
        let spec = TemplateSpec::parse(spec).unwrap();
        let given = toml::Table::new();
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        assert_eq!(
            press(&mut form, &[KeyCode::Down, KeyCode::Down, KeyCode::Enter]),
            Outcome::Open
        );
        assert_eq!(form.fields[form.current()].name, "slug");
        assert!(
            matches!(&form.mode, Mode::Edit { error: Some(why), .. } if why.contains("does not match"))
        );
        press(&mut form, &typed("ok"));
        press(&mut form, &[KeyCode::Enter]);
        let ctrl_s = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert_eq!(form.key(ctrl_s), Outcome::Generate);
    }

    #[test]
    fn when_sees_what_a_sync_sees() {
        // `a` is hidden, so its default counts; `b` follows it, as `resolve_answers` does.
        let spec = "[template]\nname = \"t\"\n[questions.off]\ntype = \"bool\"\ndefault = false\n\
                    [questions.a]\ntype = \"string\"\ndefault = \"x\"\nwhen = \"{{ off }}\"\n\
                    [questions.b]\ntype = \"string\"\nwhen = \"{{ a == 'x' }}\"\n";
        let spec = TemplateSpec::parse(spec).unwrap();
        let given = toml::Table::new();
        let form = Form::new(&spec, &given, &toml::Table::new(), None);
        let names: Vec<&str> = form
            .visible()
            .iter()
            .map(|&i| form.fields[i].name)
            .collect();
        assert_eq!(names, ["off", "b"]);
    }

    #[test]
    fn typed_answers_come_back_and_ctrl_types_nothing() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let typed: toml::Table = "name = \"shop\"".parse().unwrap();
        let mut form = Form::new(&spec, &given, &typed, None);
        assert_eq!(form.answers().get("name"), Some(&"shop".into()));
        press(&mut form, &[KeyCode::Enter]);
        form.key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        assert!(
            matches!(&form.mode, Mode::Edit { text, error: None } if typed_text(text) == "shop"),
            "{:?}",
            form.mode
        );
    }

    #[test]
    fn a_text_is_edited_where_its_cursor_is() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let mut form = Form::new(&spec, &given, &toml::Table::new(), None);
        press(&mut form, &[KeyCode::Enter, KeyCode::Home]);
        press(&mut form, &typed("my"));
        // A text of one line: a paste's lines joined, a Tab ignored.
        form.paste("x\r\ny\x1b");
        press(&mut form, &[KeyCode::Tab, KeyCode::Right, KeyCode::Delete]);
        let Mode::Edit { text, .. } = &form.mode else {
            panic!("{:?}", form.mode);
        };
        assert_eq!(typed_text(text), "myx yap");
    }

    #[test]
    fn the_folder_comes_first_and_is_no_answer() {
        let spec = TemplateSpec::parse(SPEC).unwrap();
        let given = toml::Table::new();
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("old/.tpl3k")).unwrap();
        std::fs::write(dir.path().join("old/.tpl3k/project.toml"), "").unwrap();
        let folder = crate::ui::folder_question("app");
        let mut form = Form::new(&spec, &given, &toml::Table::new(), Some(&folder));
        assert_eq!(form.fields[form.current()].name, "folder");
        assert!(!form.answers().contains_key("folder"));
        // A folder that holds a project is refused, in its popup.
        let old = dir.path().join("old").display().to_string();
        press(
            &mut form,
            &[
                KeyCode::Enter,
                KeyCode::Backspace,
                KeyCode::Backspace,
                KeyCode::Backspace,
            ],
        );
        press(&mut form, &typed(&old));
        press(&mut form, &[KeyCode::Enter]);
        assert!(
            matches!(&form.mode, Mode::Edit { error: Some(why), .. } if why.contains("already holds"))
        );
        press(&mut form, &[KeyCode::Esc]);
        assert_eq!(form.folder().as_deref(), Some("app"));
        press(
            &mut form,
            &[KeyCode::Enter, KeyCode::Char('2'), KeyCode::Enter],
        );
        assert_eq!(form.folder().as_deref(), Some("app2"));
    }
}

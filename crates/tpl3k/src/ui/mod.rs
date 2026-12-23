//! The questions of the layers generated for the first time, in one screen (ratatui).

mod draw;
mod state;

use std::io;

use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyEventKind, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::execute;
use tpl3k_core::model::{Palette, Question, QuestionType, ScreenSpec, TemplateSpec};

use state::{Form, Outcome, Screen};

/// A layer asked: one tab.
pub struct Page<'a> {
    /// Its place in the manifest's layers.
    pub layer: usize,
    pub spec: &'a TemplateSpec,
    /// The answers it already has (`[shared]`, the manifest's): not asked.
    pub given: toml::Table,
    /// The version generated, if any (a Git release); `from`: the lock's, when it moves.
    pub version: Option<String>,
    pub from: Option<String>,
    /// Where the template comes from, as the manifest says.
    pub src: String,
    /// A layer generated before: its questions are new.
    pub new: bool,
}

/// Where the screen is: the manifest's layers, the page shown first.
pub struct Context<'a> {
    pub layers: Vec<&'a str>,
    pub current: usize,
    /// Why the answers of the screen before were refused (the template's `[[checks]]`).
    pub refused: Option<String>,
    /// A new project's folder (`init`): the first row, before the template's questions.
    pub folder: Option<String>,
    /// `--color always` (`Some(true)`) or `never`.
    pub color: Option<bool>,
    /// The title and the colours of the first layer that has a `[screen]` (#255).
    pub look: Option<&'a ScreenSpec>,
}

/// What the user generates with.
pub struct Filled {
    /// By page.
    pub answers: Vec<toml::Table>,
    /// The folder of the first row, when there is one.
    pub folder: Option<String>,
}

/// The answers of each page's questions not given, or `None` when the user cancels. `typed`:
/// the answers of the screen before, by page, when they were refused.
pub fn ask(pages: &[Page], typed: &[toml::Table], at: &Context) -> io::Result<Option<Filled>> {
    let folder = at.folder.as_ref().map(|f| folder_question(f));
    let forms = pages
        .iter()
        .zip(typed)
        .enumerate()
        .map(|(i, (page, typed))| {
            // The folder is the first page's first row.
            let folder = folder.as_ref().filter(|_| i == 0);
            Form::new(page.spec, &page.given, typed, folder)
        });
    let mut screen = Screen::new(forms.collect(), at.current);
    let filled = |screen: &Screen| {
        let mut answers = vec![toml::Table::new(); pages.len()];
        for (page, form) in &screen.forms {
            answers[*page] = form.answers();
        }
        let folder = screen.forms.first().and_then(|(_, form)| form.folder());
        Filled { answers, folder }
    };
    if screen.is_empty() {
        return Ok(Some(filled(&screen)));
    }
    // The user's theme (#229), read only when the screen opens: a mistake in the config does
    // not stop a sync that asks nothing.
    let theme = match at.color {
        Some(false) => Some("none".to_owned()),
        _ => crate::trust::theme().map_err(|e| io::Error::other(e.to_string()))?,
    };
    let colors = draw::Colors::detect(theme.as_deref(), at.color == Some(true));
    let own = match theme.as_deref() {
        None | Some("3000" | "terminal" | "none") => None,
        Some(name) => {
            Some(crate::trust::theme_file(name).map_err(|e| io::Error::other(e.to_string()))?)
        }
    };
    let (title, palette) = look(theme.is_some(), own.as_ref(), at.look);
    screen.title = title;
    let mut terminal = ratatui::try_init()?;
    // Without the mouse, the keys still work; without bracketed paste, a paste comes as keys.
    let _ = execute!(io::stdout(), EnableMouseCapture);
    let _ = execute!(io::stdout(), EnableBracketedPaste);
    // Shift-Enter told apart from Enter, where the terminal can (kitty's protocol).
    let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES;
    let _ = execute!(io::stdout(), PushKeyboardEnhancementFlags(flags));
    let outcome = (|| loop {
        terminal.draw(|f| {
            draw::draw(f, at, pages, &mut screen);
            draw::paint(f.buffer_mut(), colors, &palette);
        })?;
        let outcome = match event::read()? {
            // Windows also sends the key's release.
            Event::Key(key) if key.kind == KeyEventKind::Press => screen.key(key),
            Event::Mouse(mouse) => screen.mouse(mouse),
            Event::Paste(text) => {
                screen.paste(&text);
                Outcome::Open
            }
            _ => Outcome::Open,
        };
        if outcome != Outcome::Open {
            return Ok::<_, io::Error>(outcome);
        }
    })();
    let _ = execute!(io::stdout(), PopKeyboardEnhancementFlags);
    let _ = execute!(io::stdout(), DisableMouseCapture, DisableBracketedPaste);
    ratatui::restore();
    Ok((outcome? == Outcome::Generate).then(|| filled(&screen)))
}

/// The title and the colours: the user's theme file's, else the template's; a theme the user
/// `chose` keeps the template's colours out, not its title.
fn look(
    chose: bool,
    own: Option<&ScreenSpec>,
    template: Option<&ScreenSpec>,
) -> (Option<String>, Palette) {
    let title = own.and_then(|s| s.title.as_ref());
    let title = title.or_else(|| template.and_then(|s| s.title.as_ref()));
    let from = if chose { own } else { template };
    let colors = from.and_then(|s| s.colors.clone());
    (title.cloned(), colors.unwrap_or_default())
}

/// The folder's row: a text, `--project` by default.
pub(crate) fn folder_question(folder: &str) -> Question {
    Question {
        kind: QuestionType::String,
        help: Some("The project's folder, created by Generate".into()),
        default: Some(folder.into()),
        choices: Vec::new(),
        labels: Vec::new(),
        validate: None,
        placeholder: None,
        multiline: false,
        when: None,
        secret: false,
        fields: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_users_theme_wins() {
        let spec = |text: &str| toml::from_str::<ScreenSpec>(text).unwrap();
        let template = spec("title = \"ACME\"\n[colors]\naccent = \"#ff6600\"");
        let acme = Some("ACME".to_owned());
        let orange = template.colors.clone().unwrap();
        assert_eq!(look(false, None, None), (None, Palette::default()));
        assert_eq!(look(false, None, Some(&template)), (acme.clone(), orange));
        // `theme = "3000"`, chosen.
        let (title, colors) = look(true, None, Some(&template));
        assert_eq!((title, colors), (acme.clone(), Palette::default()));
        // The user's file, whole: not mixed with the template's colours.
        let mine = spec("[colors]\nerror = \"#ff9999\"");
        let (title, colors) = look(true, Some(&mine), Some(&template));
        assert_eq!((title, colors), (acme, mine.colors.unwrap()));
        let mine = spec("title = \"Mine\"");
        let (title, colors) = look(true, Some(&mine), Some(&template));
        assert_eq!(
            (title.as_deref(), colors),
            (Some("Mine"), Palette::default())
        );
    }
}

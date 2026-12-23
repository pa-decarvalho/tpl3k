//! `[screen]`: the title and the colours of the questions' screen (#255), in a template or in a
//! user's theme file.

use serde::Deserialize;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenSpec {
    /// In place of TEMPLATOR 3000.
    pub title: Option<String>,
    pub colors: Option<Palette>,
}

/// A colour each, by role; one not given is the year 3000 theme's.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Palette {
    pub background: Rgb,
    pub popup: Rgb,
    /// The selected row's background.
    pub selection: Rgb,
    pub text: Rgb,
    pub label: Rgb,
    pub muted: Rgb,
    /// The questions' frame, the current tab, the focused button.
    pub accent: Rgb,
    /// The popups' frame, the answers changed.
    pub secondary: Rgb,
    /// The headers, the keys.
    pub highlight: Rgb,
    pub error: Rgb,
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            background: Rgb([0x14, 0x14, 0x1c]),
            popup: Rgb([0x12, 0x0a, 0x2c]),
            selection: Rgb([0x2b, 0x10, 0x55]),
            text: Rgb([0xee, 0xf1, 0xf6]),
            label: Rgb([0xc9, 0xce, 0xd6]),
            muted: Rgb([0x8a, 0x90, 0xa0]),
            accent: Rgb([0xff, 0x3d, 0x8b]),
            secondary: Rgb([0x22, 0xd3, 0xc5]),
            highlight: Rgb([0xff, 0xd2, 0x3f]),
            error: Rgb([0xff, 0x55, 0x55]),
        }
    }
}

/// Written `"#rrggbb"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Rgb(pub [u8; 3]);

impl TryFrom<String> for Rgb {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.strip_prefix('#')
            .filter(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .map(|n| {
                let [_, r, g, b] = n.to_be_bytes();
                Self([r, g, b])
            })
            .ok_or_else(|| format!("{text:?} is not a colour, as \"#ff6600\""))
    }
}

impl Rgb {
    /// WCAG's contrast with `other`: 1 (the same) to 21 (black on white).
    fn contrast(self, other: Self) -> f64 {
        let light = |Self(rgb): Self| {
            let [r, g, b] = rgb.map(|v| {
                let v = f64::from(v) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        let (a, b) = (light(self), light(other));
        a.max(b) / a.min(b)
    }
}

/// The longest title.
const TITLE: usize = 40;
/// Under it, a text is lost in its background.
const CONTRAST: f64 = 2.5;

impl ScreenSpec {
    /// A user's theme file: `[screen]` alone, as in a template.
    pub fn parse(text: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct File {
            screen: ScreenSpec,
        }
        let File { screen } = toml::from_str(text).map_err(|e| e.to_string())?;
        screen.mistake().map_or(Ok(screen), Err)
    }

    /// What is wrong with it, if anything: a title that could mislead (a control or an invisible
    /// character), a text nobody could read.
    pub fn mistake(&self) -> Option<String> {
        if let Some(title) = &self.title {
            // Hangul's fillers are letters that show nothing.
            let blank = ['\u{115f}', '\u{1160}', '\u{3164}', '\u{ffa0}'];
            let shown = |c: char| {
                (c.is_alphanumeric() && !blank.contains(&c)) || c.is_ascii_punctuation() || c == ' '
            };
            if title.trim().is_empty() || title.chars().count() > TITLE || !title.chars().all(shown)
            {
                return Some(format!(
                    "`title` is 1 to {TITLE} letters, digits, spaces and ASCII punctuation"
                ));
            }
        }
        let c = self.colors.as_ref()?;
        let texts = [
            ("text", c.text),
            ("label", c.label),
            ("muted", c.muted),
            ("accent", c.accent),
            ("secondary", c.secondary),
            ("highlight", c.highlight),
            ("error", c.error),
        ];
        let backgrounds = [
            ("background", c.background),
            ("popup", c.popup),
            ("selection", c.selection),
        ];
        backgrounds.iter().find_map(|(on, back)| {
            let (name, _) = texts.iter().find(|(_, t)| t.contrast(*back) < CONTRAST)?;
            Some(format!(
                "`{name}` cannot be read on `{on}`: too close (a colour not given is the default theme's)"
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mistake(text: &str) -> Option<String> {
        toml::from_str::<ScreenSpec>(text).unwrap().mistake()
    }

    #[test]
    fn a_title_that_cannot_mislead() {
        assert_eq!(mistake("title = \"Acme Équipe 2.0\""), None);
        let long = format!("title = {:?}", "A".repeat(41));
        for bad in [
            "title = \" \"",
            "title = \"a\\u001b[2J\"",
            "title = \"a\\u202eb\"",
            "title = \"\\u3164\"",
            &long,
        ] {
            assert!(mistake(bad).unwrap().contains("`title` is"), "{bad}");
        }
    }

    #[test]
    fn a_theme_file() {
        let ok = ScreenSpec::parse("[screen]\ntitle = \"ACME\"\n").unwrap();
        assert_eq!(ok.title.as_deref(), Some("ACME"));
        for (bad, why) in [
            ("[screen.colors]\npink = \"#ff6600\"", "unknown field"),
            ("[screen.colors]\ntext = \"#000000\"", "cannot be read"),
            ("title = \"ACME\"", "unknown field"),
        ] {
            let e = ScreenSpec::parse(bad).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
    }

    #[test]
    fn colours_that_can_be_read() {
        assert_eq!(mistake("[colors]"), None);
        assert_eq!(mistake("[colors]\naccent = \"#ff6600\""), None);
        let bad = mistake("[colors]\nmuted = \"#14141C\"").unwrap();
        assert!(
            bad.contains("`muted` cannot be read on `background`"),
            "{bad}"
        );
        // The default theme's light text on a light background.
        let bad = mistake("[colors]\nbackground = \"#ffffff\"").unwrap();
        assert!(
            bad.contains("`text` cannot be read on `background`"),
            "{bad}"
        );
        for bad in ["red", "#f60", "ff6600", "#gg0000", "#+12345"] {
            let text = format!("[colors]\naccent = {bad:?}");
            let e = toml::from_str::<ScreenSpec>(&text).unwrap_err().to_string();
            assert!(e.contains("is not a colour"), "{e}");
        }
        assert!(toml::from_str::<ScreenSpec>("[colors]\npink = \"#ff6600\"").is_err());
    }
}

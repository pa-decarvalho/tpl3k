//! Which templates may run commands on this machine (#159): `--trust`, or a prefix of their
//! source in `trusted_sources` of the user's config; the config's `theme` (#229) and
//! the theme files next to it (#255).

use std::path::PathBuf;

use miette::{IntoDiagnostic, Result, WrapErr, miette};
use tpl3k_core::model::ScreenSpec;

/// `$XDG_CONFIG_HOME/tpl3k/config.toml`, else `~/.config/tpl3k/config.toml`, on every system.
pub fn config_path() -> Option<PathBuf> {
    Some(user_dir("XDG_CONFIG_HOME", ".config")?.join("config.toml"))
}

/// `$<xdg>/tpl3k`, else `~/<fallback>/tpl3k`, on every system. A relative value is ignored, as
/// XDG says: it would name a folder of the project, which a cloned project can bring.
pub fn user_dir(xdg: &str, fallback: &str) -> Option<PathBuf> {
    let var = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|v| v.is_absolute())
    };
    let dir = var(xdg).or_else(|| {
        var("HOME")
            .or_else(|| var("USERPROFILE"))
            .map(|h| h.join(fallback))
    })?;
    Some(dir.join("tpl3k"))
}

/// The user's config, its keys checked; empty when there is none.
fn config() -> Result<toml::Table> {
    let Some(path) = config_path() else {
        return Ok(toml::Table::new());
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(toml::Table::new()),
        Err(e) => {
            return Err(e)
                .into_diagnostic()
                .wrap_err_with(|| format!("cannot read {}", path.display()));
        }
    };
    checked(&text).map_err(|why| at(&why))
}

/// The config's text, parsed, its keys known; each value is checked where it is used, so that
/// a wrong theme does not stop a trust check.
fn checked(text: &str) -> std::result::Result<toml::Table, String> {
    let config: toml::Table = text.parse().map_err(|e| format!("{e}"))?;
    match config
        .keys()
        .find(|k| !["trusted_sources", "theme"].contains(&k.as_str()))
    {
        Some(key) => Err(format!("unknown key {key:?}")),
        None => Ok(config),
    }
}

fn sources(config: &toml::Table) -> std::result::Result<Vec<&str>, String> {
    let Some(list) = config.get("trusted_sources") else {
        return Ok(Vec::new());
    };
    let texts = list
        .as_array()
        .and_then(|a| a.iter().map(|v| v.as_str()).collect());
    texts.ok_or_else(|| "trusted_sources is a list of texts".into())
}

fn theme_of(config: &toml::Table) -> std::result::Result<Option<String>, String> {
    match config.get("theme").map(|v| v.as_str()) {
        None => Ok(None),
        // A file's name, never a path.
        Some(Some(theme))
            if !theme.is_empty()
                && theme.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c)) =>
        {
            Ok(Some(theme.to_owned()))
        }
        Some(_) => Err(
            r#"theme is "3000", "terminal", "none" or the name of a file in themes/, without .toml"#
                .into(),
        ),
    }
}

/// Whether the config trusts the template: one of its `trusted_sources` starts `src`, or is
/// `<src>//<folder>`, the template's `path` or a folder above it.
pub fn trusted(src: &str, path: Option<&str>) -> Result<bool> {
    let config = config()?;
    Ok(allowed(
        &sources(&config).map_err(|why| at(&why))?,
        src,
        path,
    ))
}

/// The config's `theme` for the questions' screen, if any.
pub fn theme() -> Result<Option<String>> {
    theme_of(&config()?).map_err(|why| at(&why))
}

/// `themes/<name>.toml`, next to the config: `[screen]`, as a template's.
pub fn theme_file(name: &str) -> Result<ScreenSpec> {
    let dir = user_dir("XDG_CONFIG_HOME", ".config").unwrap_or_default();
    let path = dir.join("themes").join(format!("{name}.toml"));
    let text = std::fs::read_to_string(&path).map_err(|e| {
        at(&format!(
            "theme {name:?} is not \"3000\", \"terminal\" or \"none\", and {} cannot be read: {e}",
            path.display()
        ))
    })?;
    ScreenSpec::parse(&text).map_err(|why| miette!("{}: {why}", path.display()))
}

/// A mistake in the config, with its path.
fn at(why: &str) -> miette::Report {
    let path = config_path()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    miette!("{path}: {why}")
}

/// Whether one of `prefixes` starts `src`, or names `path` in it, by whole folders.
fn allowed(prefixes: &[&str], src: &str, path: Option<&str>) -> bool {
    // Git resolves `..` and `%2e` before it fetches: a path with them could leave the prefix.
    let dots = src.split(['/', '\\']).any(|s| s == ".." || s == ".");
    if dots || src.to_lowercase().contains("%2e") {
        return false;
    }
    // `git+` says how to fetch, not where.
    let bare = |s: &str| s.strip_prefix("git+").unwrap_or(s).to_owned();
    let src = bare(src);
    let path = path.map(|p| format!("{p}/"));
    prefixes.iter().any(|prefix| {
        let prefix = bare(prefix);
        let folder = prefix
            .strip_prefix(&src)
            .and_then(|rest| rest.strip_prefix("//"))
            .map(|folder| format!("{}/", folder.trim_end_matches('/')));
        !prefix.is_empty() && src.starts_with(&prefix)
            || folder
                .zip(path.as_ref())
                .is_some_and(|(folder, path)| path.starts_with(&folder))
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_config_is_checked() {
        let ok = super::checked("trusted_sources = [\"gh:org/\"]\ntheme = \"terminal\"\n").unwrap();
        assert_eq!(super::theme_of(&ok).unwrap().as_deref(), Some("terminal"));
        assert_eq!(super::sources(&ok).unwrap(), ["gh:org/"]);
        // A wrong theme stops the screen, not the trust check.
        let wrong = super::checked("trusted_sources = [\"gh:org/\"]\ntheme = \"../dark\"").unwrap();
        assert!(super::theme_of(&wrong).unwrap_err().contains("theme is"));
        assert_eq!(super::sources(&wrong).unwrap(), ["gh:org/"]);
        let bad = super::checked("trusted_sources = \"gh:org/\"").unwrap();
        assert!(super::sources(&bad).unwrap_err().contains("list of texts"));
        assert!(
            super::checked("colour = 1")
                .unwrap_err()
                .contains("unknown key")
        );
    }

    #[test]
    fn a_theme_is_a_name() {
        for name in ["", "../x", "a/b", "/x", "x.toml"] {
            let config = toml::Table::from_iter([("theme".to_owned(), name.into())]);
            assert!(super::theme_of(&config).is_err(), "{name}");
        }
    }

    #[test]
    fn a_prefix_of_the_source() {
        let allowed = |src| super::allowed(&["https://github.com/org/"], src, None);
        assert!(allowed("https://github.com/org/tpl"));
        assert!(allowed("git+https://github.com/org/tpl"));
        assert!(!allowed("https://github.com/org-evil/tpl"));
        assert!(!allowed("https://github.com/org/../evil/tpl"));
        assert!(!allowed("https://github.com/org/%2E%2E/evil/tpl"));
        assert!(!super::allowed(&[""], "anything", None));
    }

    #[test]
    fn a_folder_of_the_source() {
        let allowed = |prefix, path| super::allowed(&[prefix], "https://h/t.git", path);
        for prefix in [
            "https://h/t.git",
            "https://h/t.git//a",
            "git+https://h/t.git//a/",
        ] {
            assert!(allowed(prefix, Some("a")), "{prefix}");
            assert!(allowed(prefix, Some("a/b")), "{prefix}");
        }
        for path in [None, Some("a-evil"), Some("b/a")] {
            assert!(!allowed("https://h/t.git//a", path), "{path:?}");
        }
    }
}

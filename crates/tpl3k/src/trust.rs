//! Which templates may run commands on this machine (#159): `--trust`, or a prefix of their
//! source in `trusted_sources` of the user's config; the config's `theme` (#229).

use std::path::PathBuf;

use miette::{IntoDiagnostic, Result, WrapErr, miette};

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
    checked(&text).map_err(|why| miette!("{}: {why}", path.display()))
}

/// The config's text, parsed, its keys and values checked.
fn checked(text: &str) -> std::result::Result<toml::Table, String> {
    let config: toml::Table = text.parse().map_err(|e| format!("{e}"))?;
    for (key, value) in &config {
        let texts = |v: &toml::Value| v.as_array().is_some_and(|a| a.iter().all(|t| t.is_str()));
        match key.as_str() {
            "trusted_sources" if !texts(value) => {
                return Err("trusted_sources is a list of texts".into());
            }
            "theme" if !matches!(value.as_str(), Some("3000" | "terminal" | "none")) => {
                return Err(r#"theme is "3000", "terminal" or "none""#.into());
            }
            "trusted_sources" | "theme" => {}
            _ => return Err(format!("unknown key {key:?}")),
        }
    }
    Ok(config)
}

/// Whether the config trusts `src`: one of its `trusted_sources` starts it.
pub fn trusted(src: &str) -> Result<bool> {
    let config = config()?;
    let list = config.get("trusted_sources").and_then(|v| v.as_array());
    let prefixes: Vec<&str> = list
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str())
        .collect();
    Ok(allowed(&prefixes, src))
}

/// The config's `theme` for the questions' screen, if any.
pub fn theme() -> Result<Option<String>> {
    Ok(config()?
        .get("theme")
        .and_then(|v| v.as_str())
        .map(str::to_owned))
}

/// Whether one of `prefixes` starts `src`.
fn allowed(prefixes: &[&str], src: &str) -> bool {
    // Git resolves `..` and `%2e` before it fetches: a path with them could leave the prefix.
    let dots = src.split(['/', '\\']).any(|s| s == ".." || s == ".");
    if dots || src.to_lowercase().contains("%2e") {
        return false;
    }
    // `git+` says how to fetch, not where.
    let bare = |s: &str| s.strip_prefix("git+").unwrap_or(s).to_owned();
    let src = bare(src);
    prefixes
        .iter()
        .any(|prefix| !prefix.is_empty() && src.starts_with(&bare(prefix)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_config_is_checked() {
        let ok = super::checked("trusted_sources = [\"gh:org/\"]\ntheme = \"terminal\"\n").unwrap();
        assert_eq!(ok["theme"].as_str(), Some("terminal"));
        let err = |text| super::checked(text).unwrap_err();
        assert!(err("theme = \"dark\"").contains("theme is"));
        assert!(err("trusted_sources = \"gh:org/\"").contains("list of texts"));
        assert!(err("colour = 1").contains("unknown key"));
    }

    #[test]
    fn a_prefix_of_the_source() {
        let allowed = |src| super::allowed(&["https://github.com/org/"], src);
        assert!(allowed("https://github.com/org/tpl"));
        assert!(allowed("git+https://github.com/org/tpl"));
        assert!(!allowed("https://github.com/org-evil/tpl"));
        assert!(!allowed("https://github.com/org/../evil/tpl"));
        assert!(!allowed("https://github.com/org/%2E%2E/evil/tpl"));
        assert!(!super::allowed(&[""], "anything"));
    }
}

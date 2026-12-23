//! The lockfile, `.tpl3k/project.lock`: what the last successful `sync` applied. Written by the tool.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::Strategy;
use crate::Error;

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    pub version: u32,
    #[serde(default)]
    pub layers: Vec<LockLayer>,
    /// Keyed by generated path.
    #[serde(default)]
    pub files: BTreeMap<String, LockFile>,
}

impl Default for Lock {
    fn default() -> Self {
        Self {
            version: 1,
            layers: Vec::new(),
            files: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LockLayer {
    pub name: String,
    pub src: String,
    /// The tag and commit a Git source resolved to (#9); none for a local folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The template's folder in `src`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Every answer, defaults included.
    pub answers: toml::Table,
    /// The template's `[exports]`, rendered: the later layers' `layers.<name>`.
    #[serde(default, skip_serializing_if = "toml::Table::is_empty")]
    pub exports: toml::Table,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LockFile {
    pub owners: Vec<String>,
    pub strategy: Strategy,
    /// Path in the template's `template/`.
    pub source: String,
    /// `sha256:<hex>` of the content written at the last sync: the base of the next one.
    pub hash: String,
    /// Deleted locally: kept deleted, never written again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    /// The template's executable bit, at the last sync.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub executable: bool,
    /// Written with conflict markers (or a `.tpl3k-new` file) and not resolved yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub conflict: bool,
}

impl Lock {
    pub fn parse(text: &str) -> Result<Self, Error> {
        // The version first: a newer lock may have keys this tpl3k does not know.
        let table: toml::Table = toml::from_str(text).map_err(Error::Lock)?;
        let version = table.get("version").and_then(toml::Value::as_integer);
        if version != Some(1) {
            let found = version.map_or("none".to_owned(), |v| v.to_string());
            return Err(Error::Lock(serde::de::Error::custom(format!(
                "version {found} is not supported, this tpl3k reads version 1"
            ))));
        }
        let lock: Self = toml::from_str(text).map_err(Error::Lock)?;
        // Its paths are joined to the project root, its hashes name files in the cache:
        // never outside either.
        for (path, file) in &lock.files {
            crate::render::check_path(path)?;
            let hex = file.hash.strip_prefix("sha256:").unwrap_or_default();
            if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Error::Lock(serde::de::Error::custom(format!(
                    "{path}: hash {:?} is not sha256:<64 hex digits>",
                    file.hash
                ))));
            }
        }
        Ok(lock)
    }
}

impl std::fmt::Display for Lock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&toml::to_string(self).map_err(|_| std::fmt::Error)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_version_paths_and_hashes() {
        let newer = "version = 2\n[files.x]\nmerged = true\n";
        let err = Lock::parse(newer).unwrap_err().to_string();
        assert!(err.contains("version 2 is not supported"), "{err}");
        let file =
            &"owners = [\"t\"]\nstrategy = \"merge\"\nsource = \"x\"\nhash = \"sha256:{}\"\n"
                .replace("{}", &"0".repeat(64));
        for path in ["../x", "/etc/x", "a/../../x"] {
            let lock = format!("version = 1\n[files.{path:?}]\n{file}");
            assert!(
                matches!(Lock::parse(&lock), Err(Error::InvalidPath(_))),
                "{path}"
            );
        }
        let ok = format!("version = 1\n[files.\"a/b\"]\n{file}");
        assert!(Lock::parse(&ok).is_ok());
        let bad = ok.replace(&"0".repeat(64), "../../x");
        assert!(matches!(Lock::parse(&bad), Err(Error::Lock(_))));
    }
}

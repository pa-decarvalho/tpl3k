//! Git sources: one bare repository per project and source in the user's cache
//! (`~/.cache/tpl3k/git/`, `$XDG_CACHE_HOME` when set), fed by the `git`
//! command (its SSH keys and credential helpers). A template is read at a commit, without a
//! checkout: `ls-tree` gives the files and their mode, `cat-file` their content.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};

use miette::{IntoDiagnostic, Result, WrapErr, bail, miette};
use tpl3k_core::model::{self, FileEntry, Layer, TemplateSpec, Tree};
use tpl3k_core::plan;
use tpl3k_core::resolve::{self, Wanted};

use crate::template;

/// The global options that touch Git.
#[derive(Clone, Copy)]
pub struct Git {
    /// Never fetch: what is not in the cache is an error.
    pub offline: bool,
    /// Print each `git` command.
    pub verbose: bool,
    /// `upgrade`: resolve again what the manifest asks for, past the lock's commit.
    pub upgrade: bool,
    /// `--trust`: the templates may run their migrations' commands (not Git's: carried with
    /// the options every sync gets).
    pub trust: bool,
    /// `--color always` (`Some(true)`) or `never`: for the questions' screen (carried as
    /// `trust`).
    pub color: Option<bool>,
}

pub fn is_git(src: &str) -> bool {
    src.starts_with("git+") || src.contains("://")
}

/// A source given on the command line, with the template's folder in its repository:
/// `<source>//<path>`. Only for Git: in a local path, `//` is `/`. A `//` before the
/// repository's own path is part of the source, as in `ssh://host//srv/tpl.git`.
pub fn split_folder(src: &str) -> (&str, Option<&str>) {
    let (scheme, rest) = match src.split_once("://") {
        Some((scheme, rest)) => (scheme.trim_start_matches("git+"), rest),
        None => ("", src.strip_prefix("git+").unwrap_or(src)),
    };
    let start = src.len() - rest.len();
    let named = |before: &str| match scheme {
        "" | "file" => !before.is_empty(),
        _ => before.contains('/'), // after the host
    };
    match rest.match_indices("//").find(|(i, _)| named(&rest[..*i])) {
        Some((i, _)) => {
            let path = rest[i + 2..].trim_matches('/');
            (&src[..start + i], Some(path).filter(|p| !p.is_empty()))
        }
        None => (src, None),
    }
}

pub struct Repo {
    /// The project root, absolute: git runs there, so a relative source is read from it.
    root: PathBuf,
    dir: PathBuf,
    url: String,
    /// The URL without its credentials, for messages.
    shown: String,
    git: Git,
}

impl Git {
    pub fn repo(self, root: &Path, src: &str) -> Result<Repo> {
        let url = src.strip_prefix("git+").unwrap_or(src).to_owned();
        let root = std::path::absolute(root).into_diagnostic()?;
        // A URL is the same repository from every project; a path is the folder it names, so a
        // relative one from another project is another repository. The path is given whole to
        // Git: the project's folder may not exist yet (`init`).
        let remote = url.contains(':') && !Path::new(&url).is_absolute();
        let url = if remote {
            url
        } else {
            crate::sync::local_source(&root, &url).display().to_string()
        };
        let key = url.clone();
        let id = &plan::hash(key.as_bytes())["sha256:".len()..][..16];
        // Never in the project: a repository a project brings would run its hooks and config.
        let cache = crate::trust::user_dir("XDG_CACHE_HOME", ".cache").ok_or_else(|| {
            miette!("no cache folder for Git sources: set HOME or XDG_CACHE_HOME")
        })?;
        let dir = cache.join("git").join(id);
        let shown = redact(&url);
        Ok(Repo {
            root,
            dir,
            url,
            shown,
            git: self,
        })
    }
}

impl Repo {
    /// Brings every branch and tag of the source, and its default branch as `refs/tpl3k/HEAD`.
    pub fn fetch(&self) -> Result<()> {
        if self.git.offline {
            bail!("{}: needs a fetch, and --offline is set", self.shown);
        }
        // Once per command: the templates of one repository are read at the same moment.
        static FETCHED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
        let mut fetched = FETCHED.lock().unwrap_or_else(PoisonError::into_inner);
        if fetched.contains(&self.dir) {
            return Ok(());
        }
        if !self.dir.exists() {
            let dir = self.dir.to_string_lossy();
            self.run(&["init", "--quiet", "--bare", "--", &dir], None)?;
        }
        let refs = [
            "+refs/heads/*:refs/heads/*",
            "+refs/tags/*:refs/tags/*",
            "+HEAD:refs/tpl3k/HEAD",
        ];
        let mut args = vec![
            "fetch",
            "--quiet",
            "--prune",
            "--no-tags",
            // A source is never an option: `--upload-pack=<command>` would run it.
            "--",
            self.url.as_str(),
        ];
        args.extend(refs);
        self.git(&args)?;
        fetched.insert(self.dir.clone());
        Ok(())
    }

    pub fn has(&self, commit: &str) -> bool {
        let rev = format!("{commit}^{{commit}}");
        self.dir.exists()
            && self
                .git(&["cat-file", "-e", "--end-of-options", &rev])
                .is_ok()
    }

    /// The tag (or branch, or rev) and commit the layer asks for, from what was fetched.
    pub fn resolve(&self, layer: &Layer) -> Result<(Option<String>, String)> {
        let (version, rev) = match resolve::wanted(layer)? {
            Wanted::Tag(constraint) => {
                match resolve::pick_tag(&redact(&layer.src), constraint, &self.tags()?)? {
                    Some(tag) => (Some(tag.clone()), format!("refs/tags/{tag}")),
                    None => (None, "refs/tpl3k/HEAD".to_owned()),
                }
            }
            Wanted::Branch(b) => (Some(b.to_owned()), format!("refs/heads/{b}")),
            Wanted::Rev(r) => (Some(r.to_owned()), r.to_owned()),
        };
        Ok((version, self.commit(&rev)?))
    }

    pub fn tags(&self) -> Result<Vec<String>> {
        let tags = self.git(&["tag", "--list"])?;
        Ok(String::from_utf8_lossy(&tags)
            .lines()
            .map(String::from)
            .collect())
    }

    pub fn commit(&self, rev: &str) -> Result<String> {
        let commit = self
            .git(&[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &format!("{rev}^{{commit}}"),
            ])
            .wrap_err_with(|| format!("{}: {rev} not found", self.shown))?;
        Ok(String::from_utf8_lossy(&commit).trim().to_owned())
    }

    /// The template's manifest and its `folder` at `commit`, under `path` when given; the
    /// executable bit is Git's mode `100755`.
    pub fn read(&self, commit: &str, path: Option<&str>) -> Result<(TemplateSpec, Tree)> {
        // Git's name of the folder at that commit: its files are listed from it.
        let tree = path.map_or(commit.to_owned(), |path| format!("{commit}:{path}"));
        let listing = self
            .git(&[
                "ls-tree",
                "-r",
                "-z",
                "--full-tree",
                "--end-of-options",
                &tree,
            ])
            .wrap_err_with(|| match path {
                Some(path) => format!("{}: no folder {path} at {commit}", self.shown),
                None => format!("{}: cannot read {commit}", self.shown),
            })?;
        let mut specs = Vec::new();
        let mut includes = Vec::new();
        let mut listed = Vec::new();
        let include_prefix = format!("{}/", model::INCLUDES);
        for line in listing.split(|b| *b == 0).filter(|l| !l.is_empty()) {
            let line = std::str::from_utf8(line)
                .map_err(|_| miette!("{}: a path is not UTF-8", self.shown))?;
            let (meta, path) = line
                .split_once('\t')
                .expect("ls-tree: <mode> <type> <id>\\t<path>");
            let mut meta = meta.split(' ');
            let (mode, id) = (meta.next().unwrap_or(""), meta.nth(1).unwrap_or(""));
            // A folder is not listed, only its files.
            if path == model::PARTS {
                return Err(template::not_a_folder(&format!("{}: {path}", self.shown)));
            }
            if path == model::TEMPLATE || model::is_part(path) {
                specs.push((path, id, mode));
            }
            // The folder itself listed: a link or a submodule, refused by `only_plain`.
            if path.starts_with(&include_prefix) || path == model::INCLUDES {
                includes.push((path, id, mode));
            }
            listed.push((path, id, mode));
        }
        self.only_plain(&specs)?;
        let ids: Vec<&str> = specs.iter().map(|(_, id, _)| *id).collect();
        let mut texts = BTreeMap::new();
        for ((path, _, _), text) in specs.iter().zip(self.blobs(&ids)?) {
            let text = String::from_utf8(text)
                .map_err(|_| miette!("{}: {path} is not UTF-8", self.shown))?;
            texts.insert((*path).to_owned(), text);
        }
        let main = texts
            .remove(model::TEMPLATE)
            .ok_or_else(|| miette!("{}: no {} at {tree}", self.shown, model::TEMPLATE))?;
        let mut spec = TemplateSpec::parse_with(&main, texts)?;
        self.only_plain(&includes)?;
        if !includes.is_empty() {
            let ids: Vec<&str> = includes.iter().map(|(_, id, _)| *id).collect();
            for ((path, _, _), text) in includes.iter().zip(self.blobs(&ids)?) {
                // Not text, as a `.DS_Store`: no part.
                if let Ok(text) = String::from_utf8(text) {
                    spec.includes
                        .insert(path[include_prefix.len()..].to_owned(), text);
                }
            }
        }
        let prefix = format!("{}/", spec.template.folder);
        listed.retain(|(path, _, _)| path.starts_with(&prefix));
        if listed.is_empty() {
            return Err(template::no_folder(
                &spec,
                &format!("{} at {tree}", self.shown),
            ));
        }
        self.only_plain(&listed)?;
        let ids: Vec<&str> = listed.iter().map(|(_, id, _)| *id).collect();
        let tree = listed
            .iter()
            .zip(self.blobs(&ids)?)
            .map(|((path, _, mode), content)| {
                let source = path[prefix.len()..].to_owned();
                let entry = FileEntry {
                    content,
                    executable: *mode == "100755",
                    source: source.clone(),
                };
                (source, entry)
            })
            .collect();
        Ok((spec, tree))
    }

    /// Refuses a symlink or a submodule among `(path, id, mode)`.
    fn only_plain(&self, listed: &[(&str, &str, &str)]) -> Result<()> {
        let plain = |mode: &str| matches!(mode, "100644" | "100755");
        if let Some((path, _, mode)) = listed.iter().find(|(_, _, mode)| !plain(mode)) {
            bail!(
                "{}: {path}: only plain files are supported (mode {mode})",
                self.shown
            );
        }
        Ok(())
    }

    /// The contents of the blobs, in order: `git cat-file --batch`.
    fn blobs(&self, ids: &[&str]) -> Result<Vec<Vec<u8>>> {
        let input = ids.join("\n") + "\n";
        let out = self.git_with(&["cat-file", "--batch"], Some(input.as_bytes()))?;
        let mut rest = &out[..];
        let mut blobs = Vec::new();
        for _ in ids {
            let end = rest
                .iter()
                .position(|b| *b == b'\n')
                .ok_or_else(|| miette!("git cat-file: short output"))?;
            let header = String::from_utf8_lossy(&rest[..end]);
            let size: usize = header
                .rsplit(' ')
                .next()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| miette!("git cat-file: {header}"))?;
            let start = end + 1;
            blobs.push(rest[start..start + size].to_vec());
            rest = &rest[start + size + 1..];
        }
        Ok(blobs)
    }

    fn git(&self, args: &[&str]) -> Result<Vec<u8>> {
        self.git_with(args, None)
    }

    fn git_with(&self, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>> {
        let dir = self.dir.to_string_lossy();
        // Only these transports, whatever the config says: `ext::<command>` runs the command,
        // `<helper>::<address>` a `git-remote-<helper>` with an address the manifest chose.
        let mut all = vec![
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "protocol.http.allow=always",
            "-c",
            "protocol.ssh.allow=always",
            "-c",
            "protocol.git.allow=always",
            "-c",
            "protocol.file.allow=always",
            "--git-dir",
            &dir,
        ];
        all.extend(args);
        self.run(&all, input)
    }

    fn run(&self, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>> {
        let command = redact(&args.join(" "));
        if self.git.verbose {
            eprintln!("git {command}");
        }
        let mut git = Command::new("git");
        // From the project, when it exists: a path is whole (`repo`).
        if self.root.is_dir() {
            git.current_dir(&self.root);
        }
        let mut child = git
            .args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .into_diagnostic()
            .wrap_err("cannot run git: is it installed?")?;
        // Written from a thread: git answers while it reads, both pipes can fill up.
        let writer = input.map(|input| {
            let mut stdin = child.stdin.take().expect("piped");
            let input = input.to_vec();
            std::thread::spawn(move || stdin.write_all(&input))
        });
        let out = child.wait_with_output().into_diagnostic()?;
        let written = writer.map(|w| w.join().expect("writer thread"));
        // git's own error first: a writer cut short by it only says "broken pipe".
        if !out.status.success() {
            let stderr = redact(String::from_utf8_lossy(&out.stderr).trim());
            bail!("git {command} failed: {stderr}");
        }
        written.transpose().into_diagnostic()?;
        Ok(out.stdout)
    }
}

/// `scheme://user:secret@host/...` without `user:secret`.
pub(crate) fn redact(s: &str) -> String {
    let Some(start) = s.find("://").map(|i| i + 3) else {
        return s.to_owned();
    };
    let end = s[start..].find('/').map_or(s.len(), |i| start + i);
    match s[start..end].rfind('@') {
        Some(at) => format!("{}***{}", &s[..start], &s[start + at..]),
        None => s.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn redacts_credentials() {
        let r = super::redact("fetch https://me:ghp_x@github.com/o/t.git +HEAD");
        assert_eq!(r, "fetch https://***@github.com/o/t.git +HEAD");
        assert_eq!(super::redact("../tpl"), "../tpl");
    }
}

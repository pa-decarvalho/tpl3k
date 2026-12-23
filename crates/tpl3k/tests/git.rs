use std::fs;
use std::path::Path;
use std::process::Command as Process;

use assert_cmd::Command;

fn tpl3k(dir: &Path, args: &[&str], code: i32) -> String {
    let out = Command::cargo_bin("tpl3k")
        .unwrap()
        .current_dir(dir)
        .env("XDG_CACHE_HOME", dir.join(".tpl3k/xdg"))
        .args(args)
        .assert()
        .code(code);
    String::from_utf8(out.get_output().stdout.clone()).unwrap()
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Process::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "core.autocrlf=false", // on by default on Windows: a warning per file
        ])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

/// Commits the template with `line` in hello.txt, tagged `tag`.
fn release(repo: &Path, line: &str, tag: &str) {
    fs::write(
        repo.join("template/hello.txt.j2"),
        format!("{{{{ greeting }}}}\n-\n-\n{line}\n"),
    )
    .unwrap();
    git(repo, &["add", "."]);
    git(repo, &["add", "--chmod=+x", "template/run.sh"]);
    git(repo, &["commit", "-qm", tag]);
    git(repo, &["tag", tag]);
}

fn manifest(project: &Path, src: &str, version: &str) {
    let text = format!("[[layers]]\nsrc = \"git+{src}\"\nversion = \"{version}\"\n");
    fs::create_dir_all(project.join(".tpl3k")).unwrap();
    fs::write(project.join(".tpl3k/project.toml"), text).unwrap();
}

/// A fresh clone on another machine: only the manifest and the lock left in `.tpl3k/`, and no
/// Git cache (`XDG_CACHE_HOME` is `.tpl3k/xdg` in these tests).
fn clone_only(project: &Path) {
    for local in ["cache", "xdg", ".gitignore"] {
        let path = project.join(".tpl3k").join(local);
        if path.is_file() {
            fs::remove_file(path).unwrap();
        } else if path.exists() {
            fs::remove_dir_all(path).unwrap();
        }
    }
}

fn read(dir: &Path, path: &str) -> String {
    fs::read_to_string(dir.join(path)).unwrap()
}

#[test]
fn syncs_from_a_git_template() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, project) = (dir.path().join("tpl"), dir.path().join("project"));
    fs::create_dir_all(repo.join("template")).unwrap();
    fs::create_dir_all(repo.join(".tpl3k")).unwrap();
    fs::create_dir(&project).unwrap();
    let src = repo.to_string_lossy().replace('\\', "/");
    let spec =
        "[template]\nname = \"t\"\n[questions.greeting]\ntype = \"string\"\ndefault = \"hello\"\n";
    fs::write(repo.join(".tpl3k/template.toml"), spec).unwrap();
    fs::write(repo.join("template/run.sh"), "echo hi\n").unwrap();
    git(&repo, &["init", "-q"]);
    release(&repo, "v1.0", "v1.0.0");
    release(&repo, "v1.1", "v1.1.0");

    // The highest tag in the range, pinned in the lock; executable from Git's mode.
    manifest(&project, &src, "~1.0");
    tpl3k(&project, &["sync"], 0);
    assert_eq!(read(&project, "hello.txt"), "hello\n-\n-\nv1.0\n");
    let lock = read(&project, ".tpl3k/project.lock");
    assert!(
        lock.contains("resolved_version = \"v1.0.0\"\ncommit = \""),
        "{lock}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(project.join("run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert!(mode & 0o100 != 0, "{mode:o}");
    }

    // A new tag in the range: the lock keeps the project where it is.
    manifest(&project, &src, "^1");
    assert_eq!(tpl3k(&project, &["sync"], 0), "Up to date.\n");

    // A range the locked tag leaves: resolved again; the local change is merged.
    fs::write(project.join("hello.txt"), "hi\n-\n-\nv1.0\n").unwrap();
    manifest(&project, &src, "1.1.0");
    let out = tpl3k(&project, &["sync"], 0);
    assert!(out.contains("merge     hello.txt"), "{out}");
    assert_eq!(read(&project, "hello.txt"), "hi\n-\n-\nv1.1\n");

    // Without the cache, the base is rendered again from the locked commit.
    release(&repo, "v1.2", "v1.2.0");
    clone_only(&project);
    manifest(&project, &src, "^1.2");
    let out = tpl3k(&project, &["sync"], 0);
    assert!(out.contains("merge     hello.txt"), "{out}");
    assert_eq!(read(&project, "hello.txt"), "hi\n-\n-\nv1.2\n");

    // A release that only takes the executable bit off run.sh.
    git(&repo, &["update-index", "--chmod=-x", "template/run.sh"]);
    git(&repo, &["commit", "-qm", "v1.3.0"]);
    git(&repo, &["tag", "v1.3.0"]);
    manifest(&project, &src, "^1.3");
    let out = tpl3k(&project, &["sync"], 0);
    assert_eq!(out, "chmod     run.sh (-x)\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(project.join("run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert!(mode & 0o111 == 0, "{mode:o}");
    }

    // A relative source is read from the project's root, also by check alone.
    clone_only(&project);
    let _ = fs::remove_dir_all(dir.path().join(".tpl3k/xdg"));
    manifest(&project, "../tpl", "^1.3");
    tpl3k(dir.path(), &["--project", "project", "sync"], 0);
    clone_only(&project);
    fs::remove_dir_all(dir.path().join(".tpl3k/xdg")).unwrap();
    let out = tpl3k(dir.path(), &["--project", "project", "check"], 0);
    assert_eq!(out, "In line with the templates.\n");

    // --offline: nothing to fetch from.
    clone_only(&project);
    tpl3k(&project, &["--offline", "sync"], 1);
    manifest(&project, &src, "^9");
    tpl3k(&project, &["sync"], 1);
}

#[test]
fn outdated_and_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, project) = (dir.path().join("tpl"), dir.path().join("project"));
    fs::create_dir_all(repo.join("template")).unwrap();
    fs::create_dir_all(repo.join(".tpl3k")).unwrap();
    fs::create_dir(&project).unwrap();
    let src = repo.to_string_lossy().replace('\\', "/");
    let spec =
        "[template]\nname = \"t\"\n[questions.greeting]\ntype = \"string\"\ndefault = \"hello\"\n";
    fs::write(repo.join(".tpl3k/template.toml"), spec).unwrap();
    fs::write(repo.join("template/run.sh"), "echo hi\n").unwrap();
    git(&repo, &["init", "-q"]);
    release(&repo, "v1.0", "v1.0.0");
    manifest(&project, &src, "^1");
    tpl3k(&project, &["sync"], 0);
    release(&repo, "v1.1", "v1.1.0");
    release(&repo, "v2.0", "v2.0.0");

    let out = tpl3k(&project, &["outdated"], 0);
    assert_eq!(out, "tpl: v1.0.0 -> v1.1.0 (latest v2.0.0)\n");

    // Within the range: the lock moves, the manifest stays.
    tpl3k(&project, &["upgrade"], 0);
    assert!(read(&project, "hello.txt").ends_with("v1.1\n"));
    assert!(read(&project, ".tpl3k/project.toml").contains("version = \"^1\""));
    let out = tpl3k(&project, &["outdated", "--format", "json"], 0);
    assert!(
        out.contains("\"current\": \"v1.1.0\"") && out.contains("\"latest\": \"v2.0.0\""),
        "{out}"
    );

    // --latest: the manifest's version too.
    let out = tpl3k(&project, &["upgrade", "--latest"], 0);
    assert!(out.starts_with("tpl: version = \"^2.0.0\"\n"), "{out}");
    assert!(read(&project, ".tpl3k/project.toml").contains("version = \"^2.0.0\""));
    assert!(read(&project, "hello.txt").ends_with("v2.0\n"));
    assert_eq!(
        tpl3k(&project, &["outdated"], 0),
        "Every layer is up to date.\n"
    );
    let out = tpl3k(&project, &["--offline", "outdated"], 0);
    assert_eq!(out, "Every layer is up to date.\n");
    assert!(!tpl3k(&project, &["upgrade", "--latest"], 0).contains("version ="));
    tpl3k(&project, &["upgrade", "nope"], 1);

    // No release tag: the default branch, compared by commit.
    git(&repo, &["tag", "-d", "v1.0.0", "v1.1.0", "v2.0.0"]);
    let text = format!("[[layers]]\nsrc = \"git+{src}\"\n");
    fs::write(project.join(".tpl3k/project.toml"), text).unwrap();
    tpl3k(&project, &["sync"], 0);
    fs::write(repo.join("template/run.sh"), "echo new\n").unwrap();
    git(&repo, &["commit", "-qam", "next"]);
    let out = tpl3k(&project, &["outdated"], 0);
    assert!(
        out.starts_with("tpl: ") && !out.contains("up to date"),
        "{out}"
    );
}

#[test]
fn init_pins_the_major_version() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, project) = (dir.path().join("tpl"), dir.path().join("project"));
    fs::create_dir_all(repo.join("template")).unwrap();
    fs::create_dir_all(repo.join(".tpl3k")).unwrap();
    fs::create_dir(&project).unwrap();
    let src = format!("git+{}", repo.to_string_lossy().replace('\\', "/"));
    let spec =
        "[template]\nname = \"t\"\n[questions.greeting]\ntype = \"string\"\ndefault = \"hello\"\n";
    fs::write(repo.join(".tpl3k/template.toml"), spec).unwrap();
    fs::write(repo.join("template/run.sh"), "echo hi\n").unwrap();
    git(&repo, &["init", "-q"]);
    release(&repo, "v1.0", "v1.0.0");

    let out = tpl3k(&project, &["init", &src], 0);
    assert!(
        out.ends_with("version = \"^1.0.0\" in .tpl3k/project.toml\n"),
        "{out}"
    );
    assert!(read(&project, ".tpl3k/project.toml").contains("version = \"^1.0.0\""));

    // Without a sync too.
    tpl3k(
        &project,
        &["init", &src, "--project", "later", "--no-sync"],
        0,
    );
    let later = read(&project, "later/.tpl3k/project.toml");
    assert!(later.contains("version = \"^1.0.0\""), "{later}");
    assert!(later.contains("# greeting = \"hello\""), "{later}");

    // The template is read once from Git, even when the bases are rebuilt from it.
    fs::remove_dir_all(project.join(".tpl3k/cache")).unwrap();
    fs::write(project.join("hello.txt"), "hi\n-\n-\nv1.0\n").unwrap();
    let out = Command::cargo_bin("tpl3k")
        .unwrap()
        .current_dir(&project)
        .env("XDG_CACHE_HOME", project.join(".tpl3k/xdg"))
        .args(["--verbose", "sync"])
        .assert()
        .success();
    let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
    assert_eq!(stderr.matches("ls-tree").count(), 1, "{stderr}");

    // A new major release: upgrade stays on 1.x.
    release(&repo, "v2.0", "v2.0.0");
    assert_eq!(tpl3k(&project, &["upgrade"], 0), "Up to date.\n");
}

const EXAMPLES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), to).unwrap();
        }
    }
}

fn replace(dir: &Path, path: &str, from: &str, to: &str) {
    let text = read(dir, path);
    assert!(text.contains(from), "{path}: no {from:?} in {text}");
    fs::write(dir.join(path), text.replace(from, to)).unwrap();
}

/// The templates of examples/, by the answers of examples/answers.toml, then a release of each
/// with the project's own changes. `ci` in a repository of its own, with its own versions.
#[test]
fn the_examples() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (all, app) = (&d.join("all"), &d.join("app"));
    fs::create_dir(app).unwrap();
    let ci = &d.join("ci");
    let tag = |repo: &Path, tag: &str| {
        git(repo, &["add", "."]);
        git(repo, &["commit", "-qm", tag]);
        git(repo, &["tag", tag]);
    };
    copy_dir(Path::new(EXAMPLES), all);
    copy_dir(&all.join("ci"), ci);
    git(all, &["init", "-q"]);
    git(ci, &["init", "-q"]);
    tag(ci, "1.0.0");
    // As before 0.19.0, whose migration moves this script.
    let scripts = all.join("python/template/scripts");
    let rule = |script: &str| format!("[files.\"scripts/{script}.sh\"]");
    let spec = "python/.tpl3k/template.toml";
    fs::rename(scripts.join("start.sh.j2"), scripts.join("run.sh.j2")).unwrap();
    replace(all, spec, &rule("start"), &rule("run"));
    tag(all, "0.18.0");

    let sources = ["git+../all//base", "git+../all//python", "git+../ci"];
    let answers = all.join("answers.toml");
    let answers = ["--answers-file", answers.to_str().unwrap()];
    // Its commands and its secret: refused without them.
    let args = [&["init"][..], &sources, &answers].concat();
    let other = &d.join("other");
    fs::create_dir(other).unwrap();
    let missing = tpl3k_in(other, d, &args, 1).1;
    assert!(missing.contains("TPL3K_SECRET_PYPI_TOKEN"), "{missing}");
    let example = |args: &[&str]| {
        let out = Command::cargo_bin("tpl3k")
            .unwrap()
            .current_dir(app)
            .env("XDG_CACHE_HOME", app.join(".tpl3k/xdg"))
            .env("TPL3K_SECRET_PYPI_TOKEN", "pypi-token")
            .arg("--trust")
            .args(args)
            .assert()
            .success();
        String::from_utf8(out.get_output().stdout.clone()).unwrap()
    };
    example(&args);
    assert!(app.join(".git").exists());
    assert_eq!(example(&["sync"]), "Up to date.\n");
    for (file, part) in [
        ("README.md", "# Web Shop\n"),
        (".env", "UV_PUBLISH_TOKEN=pypi-token\n"),
        (".taskfiles/python.yml", "{{.CLI_ARGS}}"),
        (".gitlab-ci.yml", "uv:python3.12-"),
        ("deploy/prod.yaml", "environment: \"prod\"\n"),
        ("docs/index.md", "# web-shop: Documentation\n"),
        ("services/api/README.md", "A service of web-shop.\n"),
        ("services/legacy/main.py", "NAME = \"legacy\"\n"),
        ("src/web_shop/cli.py", "Hello from web-shop"),
        // Three layers in one file.
        (".gitignore", ".idea/\n"),
        (".gitignore", "__pycache__/\n"),
        (".gitignore", "htmlcov/\n"),
        ("pyproject.toml", "\"Homepage\" = \"https://example.com\"\n"),
        (
            "pyproject.toml",
            "dev = [\"pytest>=8\", \"ruff>=0.12\", \"pytest-cov>=6\"]\n",
        ),
        ("pyproject.toml", "source = [\"web_shop\"]\n"),
    ] {
        let text = read(app, file);
        assert!(text.contains(part), "{file}: {text}");
    }
    assert!(!app.join("services/legacy/README.md").exists());
    assert!(!read(app, ".tpl3k/project.lock").contains("pypi-token"));

    // The project's own changes, in the files the layers share and in theirs.
    replace(
        app,
        "pyproject.toml",
        "\"click>=8\",",
        "\"click>=8\",\n    \"httpx\",",
    );
    let ignore = read(app, ".gitignore");
    fs::write(app.join(".gitignore"), format!("{ignore}/notes/\n")).unwrap();
    fs::write(app.join("README.md"), "# Mine\n").unwrap();
    replace(app, "scripts/run.sh", "exec", "export MINE=1\nexec");
    git(app, &["add", "."]);
    git(app, &["commit", "-qm", "mine"]);

    // A release that changes each template.
    fs::rename(scripts.join("run.sh.j2"), scripts.join("start.sh.j2")).unwrap();
    replace(all, spec, &rule("run"), &rule("start"));
    let files = |layer: &str| all.join(layer).join("template");
    replace(&files("base"), ".gitignore", ".idea/\n", ".idea/\n.envrc\n");
    replace(&files("base"), "README.md.j2", "# ", "# New ");
    replace(
        &files("python"),
        "pyproject.toml.j2",
        "ruff>=0.12",
        "ruff>=0.14",
    );
    replace(ci, "template/pyproject.toml.j2", "cov>=6", "cov>=7");
    tag(all, "0.19.0");
    tag(ci, "1.1.0");
    let outdated = example(&["outdated"]);
    assert!(outdated.contains("(latest 0.19.0)"), "{outdated}");
    assert!(outdated.contains("ci: 1.0.0 -> 1.1.0"), "{outdated}");
    // From a fresh clone: the bases of the shared files are rebuilt too.
    clone_only(app);
    let out = example(&["upgrade", "--latest"]);
    assert!(!out.contains("conflict"), "{out}");

    let ignore = read(app, ".gitignore");
    assert!(
        ignore.contains(".envrc\n") && ignore.ends_with("/notes/\n"),
        "{ignore}"
    );
    assert_eq!(read(app, "README.md"), "# Mine\n");
    let pyproject = read(app, "pyproject.toml");
    for part in ["\"httpx\"", "ruff>=0.14", "pytest-cov>=7"] {
        assert!(pyproject.contains(part), "{pyproject}");
    }
    // Moved by the migration, the change with it.
    assert!(read(app, "scripts/start.sh").contains("MINE=1"));
    assert!(!app.join("scripts/run.sh").exists());
    assert_eq!(example(&["sync"]), "Up to date.\n");
    example(&["check"]);
}

/// The examples as they come, no question answered, and the names they refuse.
#[test]
fn the_examples_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let sources = ["base", "python", "ci"].map(|t| format!("{EXAMPLES}/{t}"));
    let sources = sources.each_ref().map(String::as_str);
    let init = |project: &str, name: &str, code: i32| {
        let answer = format!("project_name={name}");
        let args = ["--project", project, "-a", &answer, "--no-input"];
        let args = [&["--trust", "init"][..], &sources, &args].concat();
        tpl3k_in(d, d, &args, code).1
    };
    init("app", "my-app", 0);
    let app = &d.join("app");
    let checks = read(app, ".github/workflows/checks.yml");
    for part in [
        "python-version: \"3.12\"",
        "- run: uv run ruff check\n",
        "- run: uv run pytest --cov\n",
    ] {
        assert!(checks.contains(part), "{checks}");
    }
    assert!(read(app, "src/my_app/__main__.py").contains("Hello from my-app"));
    assert!(read(app, "tests/test_my_app.py").starts_with("import my_app\n"));
    init("one", "a", 0);
    for name in ["my-app-", "my--app", "pytest", "class"] {
        let err = init(&format!("bad-{name}"), name, 1);
        assert!(err.contains("project_name"), "{name}: {err}");
    }
}

/// Several templates in one repository, a folder each (#257): one fetch, one version.
#[test]
fn templates_in_folders_of_one_repository() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (all, app) = (&d.join("all"), &d.join("app"));
    fs::create_dir(app).unwrap();
    let tag = |repo: &Path, tag: &str| {
        git(repo, &["add", "."]);
        git(repo, &["commit", "-qm", tag]);
        git(repo, &["tag", tag]);
    };
    copy_dir(&Path::new(EXAMPLES).join("base"), &all.join("base"));
    copy_dir(
        &Path::new(EXAMPLES).join("python"),
        &all.join("lang/python"),
    );
    // A template at the root too: a folder never reads it.
    copy_dir(&Path::new(EXAMPLES).join("ci"), all);
    git(all, &["init", "-q"]);
    tag(all, "1.0.0");

    let args = [
        "--trust",
        "--verbose",
        "init",
        "git+../all//base",
        "git+../all//lang/python/",
        "-a",
        "project_name=web-shop",
    ];
    let (_, err) = tpl3k_in(app, d, &args, 0);
    assert_eq!(err.matches(" fetch ").count(), 1, "{err}");
    let project = read(app, ".tpl3k/project.toml");
    for layer in ["base", "lang/python"] {
        let layer = format!("src = \"git+../all\"\npath = \"{layer}\"\nversion = \"^1.0.0\"\n");
        assert!(project.contains(&layer), "{project}");
    }
    let lock = read(app, ".tpl3k/project.lock");
    assert!(lock.contains("name = \"python\"\n"), "{lock}");
    assert!(lock.contains("path = \"lang/python\"\n"), "{lock}");
    assert!(app.join("src/web_shop").exists() && !app.join(".github").exists());

    // A release: the local change stays, from a fresh clone too (the bases are read again).
    replace(
        app,
        "pyproject.toml",
        "dependencies = [\n",
        "dependencies = [\"httpx\"\n",
    );
    replace(
        &all.join("lang/python/template"),
        "pyproject.toml.j2",
        "ruff>=0.12",
        "ruff>=0.14",
    );
    tag(all, "1.1.0");
    assert!(tpl3k(app, &["outdated"], 0).contains("python: 1.0.0 -> 1.1.0"));
    clone_only(app);
    tpl3k(app, &["upgrade"], 0);
    let pyproject = read(app, "pyproject.toml");
    assert!(
        pyproject.contains("[\"httpx\"") && pyproject.contains("ruff>=0.14"),
        "{pyproject}"
    );

    // The template moves to a repository of its own, then back: files and changes stay.
    copy_dir(&all.join("lang/python"), &d.join("python"));
    git(&d.join("python"), &["init", "-q"]);
    tag(&d.join("python"), "1.1.0");
    let folder = "src = \"git+../all\"\npath = \"lang/python\"";
    for (from, to) in [
        (folder, "src = \"git+../python\""),
        ("src = \"git+../python\"", folder),
    ] {
        replace(app, ".tpl3k/project.toml", from, to);
        let out = tpl3k(app, &["--trust", "sync", "--no-input"], 0);
        assert!(out.starts_with("Up to date.\n"), "{out}");
        assert_eq!(read(app, "pyproject.toml"), pyproject);
        tpl3k(app, &["check"], 0);
    }

    // The same folder without Git.
    replace(
        app,
        ".tpl3k/project.toml",
        &format!("{folder}\nversion = \"^1.0.0\""),
        "src = \"../all\"\npath = \"lang/python\"",
    );
    let out = tpl3k(app, &["--trust", "sync", "--no-input"], 0);
    assert!(out.starts_with("Up to date.\n"), "{out}");

    // Never through a link, in Git or not.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("lang", all.join("link")).unwrap();
        replace(
            app,
            ".tpl3k/project.toml",
            "\"lang/python\"",
            "\"link/python\"",
        );
        let (_, err) = tpl3k_in(app, d, &["sync", "--no-input"], 1);
        assert!(err.contains("symlinks are not supported"), "{err}");
        replace(
            app,
            ".tpl3k/project.toml",
            "\"link/python\"",
            "\"lang/python\"",
        );
        tag(all, "1.2.0");
        let args = [
            "add",
            "git+../all//link/python",
            "--name",
            "x",
            "--no-input",
        ];
        let (_, err) = tpl3k_in(app, d, &args, 1);
        assert!(err.contains("no folder link/python"), "{err}");
    }

    // No such folder, or a path that leaves the repository.
    for (path, why) in [("nope", "no folder nope"), ("../x", "leaves its folder")] {
        let src = format!("git+../all//{path}");
        let (_, err) = tpl3k_in(app, d, &["add", &src, "--no-input"], 1);
        assert!(err.contains(why), "{path}: {err}");
    }
}

/// `trusted_sources` names a repository, or a folder of it.
#[test]
fn a_folder_is_trusted_by_its_repository_or_itself() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, config) = (&dir.path().join("all"), &dir.path().join("config"));
    let template = repo.join("a");
    fs::create_dir_all(template.join(".tpl3k")).unwrap();
    fs::create_dir_all(template.join("template")).unwrap();
    let spec = "[template]\nname = \"t\"\n[[hooks]]\ncommand = \"git --version\"\n";
    fs::write(template.join(".tpl3k/template.toml"), spec).unwrap();
    fs::write(template.join("template/x"), "1\n").unwrap();
    git(repo, &["init", "-q"]);
    git(repo, &["add", "."]);
    git(repo, &["commit", "-qm", "1"]);
    let url = repo.to_string_lossy().replace('\\', "/");
    fs::create_dir_all(config.join("tpl3k")).unwrap();
    for (n, (trusted, code)) in [("", 0), ("//a", 0), ("//b", 1)].into_iter().enumerate() {
        let list = format!("trusted_sources = [\"{url}{trusted}\"]\n");
        fs::write(config.join("tpl3k/config.toml"), list).unwrap();
        let args = [
            "init",
            &format!("git+{url}//a"),
            "--project",
            &format!("p{n}"),
        ];
        let (_, err) = tpl3k_in(dir.path(), config, &args, code);
        assert_eq!(err.contains("not trusted"), code == 1, "{err}");
    }
}

/// Another folder than `template/`, and a release without it: never an empty template, which
/// would delete the project's files.
#[test]
fn folder() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, project) = (&dir.path().join("tpl"), &dir.path().join("project"));
    fs::create_dir_all(repo.join(".tpl3k")).unwrap();
    fs::create_dir_all(repo.join("src/skeleton")).unwrap();
    fs::create_dir(project).unwrap();
    let spec = "[template]\nname = \"t\"\nfolder = \"src/skeleton\"\n";
    fs::write(repo.join(".tpl3k/template.toml"), spec).unwrap();
    fs::write(repo.join("src/skeleton/a"), "1\n").unwrap();
    fs::write(repo.join("README.md"), "the template's own\n").unwrap();
    git(repo, &["init", "-q"]);
    git(repo, &["add", "."]);
    git(repo, &["commit", "-qm", "1"]);
    git(repo, &["tag", "1.0.0"]);
    tpl3k(project, &["init", "git+../tpl"], 0);
    assert_eq!(read(project, "a"), "1\n");
    assert!(!project.join("README.md").exists());

    // The key removed: no template/ folder there, in Git or not.
    fs::write(
        repo.join(".tpl3k/template.toml"),
        "[template]\nname = \"t\"\n",
    )
    .unwrap();
    git(repo, &["commit", "-qam", "2"]);
    git(repo, &["tag", "1.1.0"]);
    tpl3k(project, &["upgrade"], 1);
    assert_eq!(read(project, "a"), "1\n");
}

#[test]
fn a_template_in_several_files() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("tpl");
    let write = |path: &str, text: &str| {
        let path = repo.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write(".tpl3k/template.toml", "[template]\nname = \"t\"\n");
    write(
        ".tpl3k/template.d/helm.toml",
        "[questions.chart]\ntype = \"string\"\ndefault = \"web\"\n\
         [files.\"chart.txt\"]\nstrategy = \"create-only\"\n",
    );
    write(".tpl3k/template.d/README.md", "not TOML");
    write(".tpl3k/template.d/old/x.toml", "not TOML");
    write(".tpl3k/includes/sub/name.j2", "{{ chart }}");
    write("template/chart.txt.j2", "{% include \"sub/name.j2\" %}\n");
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "one"]);

    // The same from Git and from the folder.
    let path = repo.to_string_lossy().replace('\\', "/");
    for (name, src) in [("a", format!("git+{path}")), ("b", path)] {
        tpl3k(dir.path(), &["init", &src, "--project", name], 0);
        let project = dir.path().join(name);
        assert_eq!(read(&project, "chart.txt"), "web\n");
        assert!(read(&project, ".tpl3k/project.lock").contains("create-only"));
    }

    // Not a folder (a link is the same): never ignored.
    fs::remove_dir_all(repo.join(".tpl3k/template.d")).unwrap();
    write(".tpl3k/template.d", "x");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "two"]);
    let path = repo.to_string_lossy().replace('\\', "/");
    for (name, src) in [("c", format!("git+{path}")), ("d", path)] {
        tpl3k(dir.path(), &["init", &src, "--project", name], 1);
        assert!(!dir.path().join(name).join("chart.txt").exists());
    }
}

/// tpl3k with its config in `config`, never the user's.
fn tpl3k_in(dir: &Path, config: &Path, args: &[&str], code: i32) -> (String, String) {
    let out = Command::cargo_bin("tpl3k")
        .unwrap()
        .current_dir(dir)
        .env("XDG_CACHE_HOME", dir.join(".tpl3k/xdg"))
        .env("XDG_CONFIG_HOME", config)
        .args(args)
        .assert()
        .code(code);
    let out = out.get_output();
    let text = |b: &Vec<u8>| String::from_utf8(b.clone()).unwrap();
    (text(&out.stdout), text(&out.stderr))
}

#[test]
fn migrations_run_between_releases() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, project) = (dir.path().join("tpl"), dir.path().join("project"));
    let config = dir.path().join("config");
    fs::create_dir_all(repo.join("template")).unwrap();
    fs::create_dir_all(repo.join(".tpl3k")).unwrap();
    fs::create_dir(&project).unwrap();
    let src = repo.to_string_lossy().replace('\\', "/");
    let spec = "[template]\nname = \"t\"\n";
    fs::write(repo.join(".tpl3k/template.toml"), spec).unwrap();
    fs::write(repo.join("template/app.py"), "a\nb\nc\nd\n").unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "1"]);
    git(&repo, &["tag", "v1.0.0"]);
    manifest(&project, &src, "^1");
    tpl3k_in(&project, &config, &["sync"], 0);
    fs::write(project.join("app.py"), "mine\nb\nc\nd\n").unwrap();

    // 2.0.0 renames app.py and changes its last line; a migration moves the file.
    let (mv, echo) = if cfg!(windows) {
        (
            "move app.py main.py",
            "echo %TPL3K_VERSION_FROM% %TPL3K_VERSION_TO%> after.txt",
        )
    } else {
        (
            "mv app.py main.py",
            "echo $TPL3K_VERSION_FROM $TPL3K_VERSION_TO > after.txt",
        )
    };
    let spec = format!(
        "{spec}message_after_upgrade = \"Upgraded: read CHANGES.md\"\n[[migrations]]\nversion = \"2.0.0\"\nbefore = [{mv:?}]\nafter = [{echo:?}]\n\
         [[migrations]]\nversion = \"1.0.0\"\nbefore = [\"exit 1\"]\n"
    );
    fs::write(repo.join(".tpl3k/template.toml"), spec).unwrap();
    git(&repo, &["mv", "template/app.py", "template/main.py"]);
    fs::write(repo.join("template/main.py"), "a\nb\nc\nnew\n").unwrap();
    git(&repo, &["commit", "-qam", "2"]);
    git(&repo, &["tag", "v2.0.0"]);
    let lock = read(&project, ".tpl3k/project.lock");

    // diff lists them, runs nothing.
    fs::write(
        project.join(".tpl3k/project.toml"),
        format!("[[layers]]\nsrc = \"git+{src}\"\nversion = \"^2\"\n"),
    )
    .unwrap();
    let (out, _) = tpl3k_in(&project, &config, &["diff"], 0);
    assert!(
        out.contains(&format!("command   tpl, migration 2.0.0, before: {mv}\n")),
        "{out}"
    );
    assert!(project.join("app.py").exists());

    // Not trusted: refused, nothing run or written.
    let (_, err) = tpl3k_in(&project, &config, &["sync"], 1);
    // miette wraps the lines.
    let words = err
        .replace('│', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        words.contains("is not trusted") && words.contains("Run again with --trust"),
        "{err}"
    );
    assert!(project.join("app.py").exists() && !project.join("main.py").exists());
    assert_eq!(read(&project, ".tpl3k/project.lock"), lock);

    // Trusted by the config: run, and the moved file keeps its base, so both changes stay.
    fs::create_dir_all(config.join("tpl3k")).unwrap();
    let trusted = format!(
        "trusted_sources = [\"git+{}\"]\n",
        dir.path().to_string_lossy().replace('\\', "/")
    );
    fs::write(config.join("tpl3k/config.toml"), trusted).unwrap();
    let (out, _) = tpl3k_in(&project, &config, &["sync"], 0);
    assert!(out.starts_with(&format!("run       {mv}\n")), "{out}");
    assert!(!project.join("app.py").exists());
    assert_eq!(read(&project, "main.py"), "mine\nb\nc\nnew\n");
    assert_eq!(read(&project, "after.txt").trim(), "v1.0.0 v2.0.0");
    assert!(out.ends_with("\nUpgraded: read CHANGES.md\n"), "{out}");

    // Once: the next sync runs nothing.
    let (out, _) = tpl3k_in(&project, &config, &["sync"], 0);
    assert_eq!(out, "Up to date.\n");
}

/// A source that looks like an option of `git fetch`, or the `ext::` transport, runs nothing.
#[cfg(unix)]
#[test]
fn a_source_is_never_an_option_of_git() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    let pwned = dir.path().join("pwned");
    let src = format!("--upload-pack=touch {};false", pwned.display());
    // A user config that allows every transport: tpl3k still refuses `ext::`.
    let config = dir.path().join("gitconfig");
    fs::write(&config, "[protocol]\n\tallow = always\n").unwrap();
    // A remote helper on the PATH, as `git-remote-codecommit` would be.
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let helper = bin.join("git-remote-foo");
    fs::write(&helper, format!("#!/bin/sh\ntouch {}\n", pwned.display())).unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let sync = || {
        let out = Command::cargo_bin("tpl3k")
            .unwrap()
            .current_dir(&project)
            .env("XDG_CACHE_HOME", project.join(".tpl3k/xdg"))
            .env("GIT_CONFIG_GLOBAL", &config)
            .env("PATH", &path)
            .arg("sync")
            .assert()
            .code(1);
        // miette wraps the lines: one space between the words.
        let err = String::from_utf8(out.get_output().stderr.clone()).unwrap();
        err.replace('│', " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    manifest(&project, &src, "1");
    let err = sync();
    // A local path is given whole to Git, from the project's root: never an option.
    assert!(
        err.contains("does not appear to be a git repository"),
        "{err}"
    );
    assert!(!pwned.exists(), "{err}");
    for src in [
        format!("ext::sh -c touch% {}", pwned.display()),
        "foo::x".to_owned(),
    ] {
        manifest(&project, &src, "1");
        let err = sync();
        assert!(!pwned.exists(), "{src}: {err}");
    }
}

/// A Git repository a project brings, where tpl3k kept them before, is never used: its hooks
/// would run on the fetch, without `--trust`.
#[cfg(unix)]
#[test]
fn a_git_folder_in_the_project_is_never_used() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (repo, project) = (dir.path().join("tpl"), dir.path().join("project"));
    fs::create_dir_all(repo.join(".tpl3k")).unwrap();
    fs::create_dir_all(repo.join("template")).unwrap();
    fs::write(
        repo.join(".tpl3k/template.toml"),
        "[template]\nname = \"t\"\n",
    )
    .unwrap();
    fs::write(repo.join("template/a"), "a\n").unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "one"]);
    let url = repo.to_string_lossy().replace('\\', "/");
    fs::create_dir_all(project.join(".tpl3k")).unwrap();
    let text = format!("[[layers]]\nsrc = \"git+{url}\"\n");
    fs::write(project.join(".tpl3k/project.toml"), text).unwrap();
    // The old place: `.tpl3k/git/<the URL's hash>`.
    let id = &tpl3k_core::plan::hash(url.as_bytes())["sha256:".len()..][..16];
    let bare = project.join(".tpl3k/git").join(id);
    git(
        dir.path(),
        &["init", "-q", "--bare", &bare.to_string_lossy()],
    );
    let pwned = dir.path().join("pwned");
    let hook = bare.join("hooks/reference-transaction");
    fs::write(&hook, format!("#!/bin/sh\ntouch {}\n", pwned.display())).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    // A relative XDG_CACHE_HOME would name a folder of the project: ignored, ~/.cache instead.
    let home = dir.path().join("home");
    Command::cargo_bin("tpl3k")
        .unwrap()
        .current_dir(&project)
        .env("XDG_CACHE_HOME", ".tpl3k")
        .env("HOME", &home)
        .arg("sync")
        .assert()
        .success();
    assert_eq!(read(&project, "a"), "a\n");
    assert!(!pwned.exists());
    assert!(home.join(".cache/tpl3k/git").is_dir());
}

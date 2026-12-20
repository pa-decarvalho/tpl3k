use std::fs;
use std::path::Path;

use assert_cmd::Command;

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/python");

fn tpl3k(dir: &Path, args: &[&str]) -> String {
    tpl3k_code(dir, args, 0)
}

/// Runs in `dir` and checks the exit code.
fn tpl3k_code(dir: &Path, args: &[&str], code: i32) -> String {
    let out = Command::cargo_bin("tpl3k")
        .unwrap()
        .current_dir(dir)
        .args(args)
        .assert()
        .code(code);
    String::from_utf8(out.get_output().stdout.clone()).unwrap()
}

fn read(dir: &Path, path: &str) -> String {
    fs::read_to_string(dir.join(path)).unwrap()
}

fn set_python(dir: &Path, version: &str) {
    let manifest = read(dir, ".tpl3k/project.toml");
    let manifest = match manifest.find("[layers.answers]") {
        Some(i) => manifest[..i].to_string(),
        None => manifest,
    };
    let answers = format!("[layers.answers]\npython_version = \"{version}\"\n");
    fs::write(dir.join(".tpl3k/project.toml"), manifest + &answers).unwrap();
}

#[test]
fn sync_writes_once_then_keeps_local_changes() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();

    let out = tpl3k(d, &["init", FIXTURE]);
    assert!(out.contains("write     pyproject.toml"), "{out}");
    assert!(read(d, "pyproject.toml").contains(">=3.12"));
    let lock = read(d, ".tpl3k/project.lock");
    assert_eq!(read(d, ".tpl3k/.gitignore"), "/cache/\n");
    assert!(d.join(".tpl3k/cache").read_dir().unwrap().count() > 0);
    assert!(
        lock.contains("[files.\"src/my_app/__init__.py\"]"),
        "{lock}"
    );

    // Two syncs in a row: the second writes nothing, but replaces the old ignore-all rule.
    fs::write(d.join(".tpl3k/.gitignore"), "*\n").unwrap();
    assert_eq!(tpl3k(d, &["sync"]), "Up to date.\n");
    assert_eq!(read(d, ".tpl3k/.gitignore"), "/cache/\n");
    assert_eq!(read(d, ".tpl3k/project.lock"), lock);

    // A new answer: diff shows it, writes nothing; the sync writes it.
    set_python(d, "3.13");
    let out = tpl3k(d, &["diff"]);
    assert!(out.contains("+++ b/pyproject.toml"), "{out}");
    assert!(read(d, "pyproject.toml").contains(">=3.12"));
    tpl3k(d, &["sync"]);
    assert!(read(d, "pyproject.toml").contains(">=3.13"));

    // Changed locally and in the template, apart: merged.
    let local = read(d, "pyproject.toml").replace("[project]", "[project]\nversion = \"1\"");
    fs::write(d.join("pyproject.toml"), &local).unwrap();
    set_python(d, "3.11");
    let out = tpl3k(d, &["sync", "--no-input"]);
    assert!(out.contains("merge     pyproject.toml"), "{out}");
    assert_eq!(read(d, "pyproject.toml"), local.replace("3.13", "3.11"));

    // On the same line: conflict markers, exit code 2, recorded in the lock.
    let local = read(d, "pyproject.toml").replace(">=3.11", ">=3.10");
    fs::write(d.join("pyproject.toml"), &local).unwrap();
    set_python(d, "3.12");
    let out = tpl3k_code(d, &["sync"], 2);
    assert!(out.contains("conflict  pyproject.toml"), "{out}");
    let merged = read(d, "pyproject.toml");
    assert!(merged.contains("<<<<<<< local\nrequires-python = \">=3.10\"\n=======\nrequires-python = \">=3.12\"\n>>>>>>> template\n"), "{merged}");
    assert!(read(d, ".tpl3k/project.lock").contains("conflict = true"));
    assert_eq!(tpl3k(d, &["sync"]), "Up to date.\n");

    // Deleted locally: reported once, never written again.
    fs::remove_file(d.join(".gitlab-ci.yml")).unwrap();
    let out = tpl3k(d, &["sync"]);
    assert!(
        out.contains("keep      .gitlab-ci.yml: deleted locally"),
        "{out}"
    );
    let out = tpl3k(d, &["sync"]);
    assert!(
        !out.contains(".gitlab-ci.yml") && !d.join(".gitlab-ci.yml").exists(),
        "{out}"
    );

    // --restore brings it back; a file that is there cannot be restored.
    let out = tpl3k(d, &["sync", "--restore", "./.gitlab-ci.yml"]);
    assert!(out.contains("write     .gitlab-ci.yml"), "{out}");
    assert!(!read(d, ".tpl3k/project.lock").contains("deleted = true"));
    tpl3k_code(d, &["sync", "--restore", ".gitlab-ci.yml"], 1);
}

#[test]
fn init_stores_src_from_the_project_root() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    fs::create_dir_all(d.join("tpl/template")).unwrap();
    fs::create_dir_all(d.join("tpl/.tpl3k")).unwrap();
    fs::write(
        d.join("tpl/.tpl3k/template.toml"),
        "[template]\nname = \"tpl\"\n",
    )
    .unwrap();
    fs::write(d.join("tpl/template/x"), "x\n").unwrap();

    // The project's folder does not exist yet.
    tpl3k(d, &["--project", "proj", "init", "tpl"]);
    assert!(read(d, "proj/.tpl3k/project.toml").contains("src = \"../tpl\""));
    assert_eq!(read(d, "proj/x"), "x\n");
    assert_eq!(tpl3k(&d.join("proj"), &["sync"]), "Up to date.\n");
}

#[test]
fn status_diff_check_and_resolve() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    tpl3k(d, &["init", FIXTURE]);
    assert_eq!(tpl3k(d, &["check"]), "In line with the templates.\n");

    // diff shows what a sync would write; check finds the drift.
    set_python(d, "3.13");
    let out = tpl3k(d, &["diff", "./pyproject.toml"]);
    assert!(
        out.contains("--- a/pyproject.toml\n+++ b/pyproject.toml\n")
            && out.contains("-requires-python = \">=3.12\"\n+requires-python = \">=3.13\"\n"),
        "{out}"
    );
    assert_eq!(tpl3k(d, &["diff", "cli.py"]), "");
    let out = tpl3k_code(d, &["check"], 3);
    assert!(out.contains("drift     pyproject.toml"), "{out}");

    // A conflict: status and check show it, resolve waits for the markers to go.
    let local = read(d, "pyproject.toml").replace(">=3.12", ">=3.10");
    fs::write(d.join("pyproject.toml"), local).unwrap();
    tpl3k_code(d, &["sync"], 2);
    let out = tpl3k(d, &["status"]);
    assert!(out.contains("conflict  pyproject.toml (python)"), "{out}");
    let out = tpl3k(d, &["status", "--format", "json"]);
    assert!(out.contains("\"state\": \"conflict\""), "{out}");
    let out = tpl3k_code(d, &["check", "--format", "json"], 3);
    assert!(
        out.contains("\"conflicts\": [\n    \"pyproject.toml\"\n  ]"),
        "{out}"
    );
    let out = tpl3k(d, &["status"]);
    assert!(out.contains("markers are still in the file"), "{out}");
    // Fixed by hand, its markers gone: closed, no `resolve` step; the sync writes the lock.
    let fixed = "[project]\nname = \"my-app\"\nrequires-python = \">=3.10\"\n";
    fs::write(d.join("pyproject.toml"), fixed).unwrap();
    let out = tpl3k(d, &["status"]);
    assert!(out.contains("changed   pyproject.toml"), "{out}");
    tpl3k(d, &["sync"]);
    tpl3k(d, &["check"]);
    assert!(!read(d, ".tpl3k/project.lock").contains("conflict = true"));
}

#[test]
fn several_layers() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    tpl3k(d, &["init", FIXTURE]);
    let one_layer = read(d, ".tpl3k/project.toml");
    fs::create_dir_all(d.join("ci/template")).unwrap();
    fs::create_dir_all(d.join("ci/.tpl3k")).unwrap();
    fs::write(
        d.join("ci/.tpl3k/template.toml"),
        "[template]\nname = \"ci\"\n",
    )
    .unwrap();
    fs::write(d.join("ci/template/.gitlab-ci.yml"), "ci\n").unwrap();
    fs::write(d.join("ci/template/extra"), "1\n").unwrap();
    let two_layers = format!("{one_layer}\n[[layers]]\nsrc = \"ci\"\n");
    fs::write(d.join(".tpl3k/project.toml"), &two_layers).unwrap();

    // Both render .gitlab-ci.yml: refused, nothing written.
    tpl3k_code(d, &["sync"], 1);
    assert!(!d.join("extra").exists());

    let owned = format!("{two_layers}\n[files.\".gitlab-ci.yml\"]\nowner = \"ci\"\n");
    fs::write(d.join(".tpl3k/project.toml"), owned).unwrap();
    let out = tpl3k(d, &["sync"]);
    assert!(out.contains("write     .gitlab-ci.yml"), "{out}");
    assert_eq!(read(d, ".gitlab-ci.yml"), "ci\n");
    assert!(tpl3k(d, &["status", "--format", "json"]).contains("\"ci\""));

    // A layer named: only that layer.
    fs::write(d.join("ci/template/extra"), "2\n").unwrap();
    assert_eq!(tpl3k(d, &["sync", "ci"]), "write     extra\n");
    tpl3k_code(d, &["sync", "nope"], 1);

    // The layer removed: its file deleted, .gitlab-ci.yml back to the python layer's.
    fs::write(d.join(".tpl3k/project.toml"), &one_layer).unwrap();
    let out = tpl3k(d, &["sync"]);
    assert!(out.contains("delete    extra"), "{out}");
    assert!(read(d, ".gitlab-ci.yml").starts_with("test:"), "{out}");
    assert_eq!(tpl3k(d, &["sync"]), "Up to date.\n");
}

#[test]
fn add_and_remove() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    tpl3k(d, &["init", FIXTURE]);
    fs::create_dir_all(d.join("ci/template")).unwrap();
    fs::create_dir_all(d.join("ci/.tpl3k")).unwrap();
    let spec =
        "[template]\nname = \"ci\"\n[questions.stage]\ntype = \"string\"\ndefault = \"test\"\n";
    fs::write(d.join("ci/.tpl3k/template.toml"), spec).unwrap();
    fs::write(d.join("ci/template/ci.txt.j2"), "{{ stage }}\n").unwrap();

    let out = tpl3k(d, &["add", "ci"]);
    assert!(out.contains("write     ci.txt"), "{out}");
    assert_eq!(read(d, "ci.txt"), "test\n");
    assert!(read(d, ".tpl3k/project.toml").contains("src = \"ci\""));

    // An answer changed in the manifest, then sync.
    let manifest = read(d, ".tpl3k/project.toml") + "\n[layers.answers]\nstage = \"deploy\"\n";
    fs::write(d.join(".tpl3k/project.toml"), &manifest).unwrap();
    tpl3k(d, &["sync"]);
    assert_eq!(read(d, "ci.txt"), "deploy\n");

    // Refused: the manifest is left as it was.
    tpl3k_code(d, &["add", "ci"], 1);
    assert_eq!(read(d, ".tpl3k/project.toml"), manifest);

    let out = tpl3k(d, &["remove", "ci"]);
    assert!(out.contains("delete    ci.txt"), "{out}");
    assert!(!read(d, ".tpl3k/project.toml").contains("src = \"ci\""));
    tpl3k_code(d, &["remove", "ci"], 1);
}

#[test]
fn says_when_a_base_is_lost() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    fs::create_dir_all(d.join("t/.tpl3k")).unwrap();
    fs::create_dir_all(d.join("t/template")).unwrap();
    let spec = "[template]\nname = \"t\"\n[files.i]\nstrategy = \"append\"\n";
    fs::write(d.join("t/.tpl3k/template.toml"), spec).unwrap();
    fs::write(d.join("t/template/i"), "1\n").unwrap();
    fs::write(d.join("t/template/f"), "a\n1\nb\n").unwrap();
    tpl3k(d, &["init", "t"]);
    let stderr = |code| {
        let out = Command::cargo_bin("tpl3k")
            .unwrap()
            .current_dir(d)
            .arg("sync")
            .assert()
            .code(code);
        String::from_utf8(out.get_output().stderr.clone()).unwrap()
    };

    // A local folder has no old version to render again: a conflict, and a merge that puts
    // back the block deleted here.
    fs::remove_dir_all(d.join(".tpl3k/cache")).unwrap();
    fs::write(d.join("f"), "a\n1\nb\nmine\n").unwrap();
    fs::write(d.join("i"), "mine\n").unwrap();
    fs::write(d.join("t/template/f"), "a\n2\nb\n").unwrap();
    fs::write(d.join("t/template/i"), "2\n").unwrap();
    let err = stderr(2);
    assert!(err.contains("warning: f: its last version"), "{err}");
    assert!(err.contains("warning: i: its last version"), "{err}");

    // With the cache: the same kind of conflict, no warning.
    fs::write(d.join("f"), "a\nmine\nb\n").unwrap();
    fs::write(d.join("t/template/f"), "a\n3\nb\n").unwrap();
    assert_eq!(stderr(2), "");
}

#[test]
fn one_folder_per_item() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let service = d.join("t/template/services/{% for s in services %}{{ s }}{% endfor %}");
    fs::create_dir_all(d.join("t/.tpl3k")).unwrap();
    fs::create_dir_all(&service).unwrap();
    let spec = "[template]\nname = \"t\"\n[questions.services]\ntype = \"list\"\n\
                default = [\"api\", \"web\"]\n";
    fs::write(d.join("t/.tpl3k/template.toml"), spec).unwrap();
    fs::write(service.join("main.py.j2"), "print(\"{{ s }}\")\n").unwrap();
    fs::write(service.join("run.sh"), "run\n").unwrap();
    tpl3k(d, &["init", "t"]);
    assert_eq!(read(d, "services/api/main.py"), "print(\"api\")\n");
    assert_eq!(read(d, "services/web/main.py"), "print(\"web\")\n");
    assert_eq!(tpl3k(d, &["sync"]), "Up to date.\n");

    // Another item, one less: its unchanged file goes, the changed one is kept.
    fs::write(d.join("services/web/main.py"), "mine\n").unwrap();
    let manifest = read(d, ".tpl3k/project.toml");
    let answers = "[layers.answers]\nservices = [\"api\", \"db\"]\n";
    fs::write(d.join(".tpl3k/project.toml"), manifest + answers).unwrap();
    tpl3k(d, &["sync"]);
    assert_eq!(read(d, "services/db/main.py"), "print(\"db\")\n");
    assert_eq!(read(d, "services/web/main.py"), "mine\n");
    assert!(!d.join("services/web/run.sh").exists());
    assert_eq!(tpl3k(d, &["sync"]), "Up to date.\n");
}

#[test]
fn init_adopts_an_existing_project() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    fs::create_dir_all(d.join("tpl/.tpl3k")).unwrap();
    fs::create_dir_all(d.join("tpl/template")).unwrap();
    let rules = "[template]\nname = \"t\"\n\
        [files.once]\nstrategy = \"create-only\"\n\
        [files.shared]\nstrategy = \"append\"\n";
    fs::write(d.join("tpl/.tpl3k/template.toml"), rules).unwrap();
    for name in ["new", "same", "different", "once", "shared"] {
        fs::write(d.join("tpl/template").join(name), "template\n").unwrap();
    }
    let p = &d.join("proj");
    fs::create_dir(p).unwrap();
    fs::write(p.join("same"), "template\n").unwrap();
    for name in ["different", "once", "shared", "other"] {
        fs::write(p.join(name), "mine\n").unwrap();
    }

    tpl3k_code(p, &["init", "../tpl"], 2);
    assert_eq!(read(p, "new"), "template\n");
    assert_eq!(read(p, "same"), "template\n");
    assert_eq!(read(p, "once"), "mine\n");
    assert_eq!(read(p, "other"), "mine\n");
    assert!(read(p, "shared").starts_with("mine\n# >>> tpl3k:tpl "));
    assert_eq!(
        read(p, "different"),
        "<<<<<<< local\nmine\n=======\ntemplate\n>>>>>>> template\n"
    );

    // Our version kept whole: the next sync leaves it alone.
    fs::write(p.join("different"), "mine\n").unwrap();
    assert_eq!(tpl3k(p, &["sync"]), "resolved  different\n");
    assert_eq!(tpl3k(p, &["sync"]), "Up to date.\n");
    assert_eq!(read(p, "different"), "mine\n");
}

/// A project `proj` of a template with `src/{{ pkg }}/main.py`, `pkg` being `Old`.
fn project_with_a_package(d: &Path) -> std::path::PathBuf {
    fs::create_dir_all(d.join("tpl/.tpl3k")).unwrap();
    fs::create_dir_all(d.join("tpl/template/src/{{ pkg }}")).unwrap();
    fs::write(
        d.join("tpl/.tpl3k/template.toml"),
        "[template]\nname = \"t\"\n[questions.pkg]\ntype = \"string\"\ndefault = \"Old\"\n",
    )
    .unwrap();
    fs::write(
        d.join("tpl/template/src/{{ pkg }}/main.py.j2"),
        "name = \"{{ pkg }}\"\n\n\n\nrun()\n",
    )
    .unwrap();
    let p = d.join("proj");
    fs::create_dir(&p).unwrap();
    tpl3k(&p, &["init", "../tpl"]);
    let mine = format!("{}mine()\n", read(&p, "src/Old/main.py"));
    fs::write(p.join("src/Old/main.py"), mine).unwrap();
    p
}

fn rename_package(p: &Path, name: &str) {
    let manifest = read(p, ".tpl3k/project.toml");
    let manifest = format!("{manifest}[layers.answers]\npkg = \"{name}\"\n");
    fs::write(p.join(".tpl3k/project.toml"), manifest).unwrap();
}

#[test]
fn a_changed_file_follows_an_answer() {
    let dir = tempfile::tempdir().unwrap();
    let p = &project_with_a_package(dir.path());
    rename_package(p, "new");
    let out = tpl3k(p, &["diff"]);
    assert!(
        out.starts_with("move src/Old/main.py -> src/new/main.py\n")
            && out.contains("--- a/src/Old/main.py\n+++ b/src/new/main.py\n")
            && !out.contains("-mine()"),
        "{out}"
    );
    assert_eq!(tpl3k(p, &["diff", "src/Old/main.py"]), out);
    let out = tpl3k_code(p, &["check"], 3);
    assert_eq!(out.matches("src/new/main.py").count(), 1, "{out}");
    assert_eq!(
        tpl3k(p, &["sync"]),
        "move      src/Old/main.py -> src/new/main.py\nmerge     src/new/main.py\n"
    );
    assert_eq!(
        read(p, "src/new/main.py"),
        "name = \"new\"\n\n\n\nrun()\nmine()\n"
    );
    assert!(!p.join("src/Old").exists());
    assert_eq!(tpl3k(p, &["sync"]), "Up to date.\n");
}

#[test]
fn a_folder_changes_case() {
    let dir = tempfile::tempdir().unwrap();
    let p = &project_with_a_package(dir.path());
    rename_package(p, "old");
    tpl3k(p, &["sync"]);
    let names: Vec<_> = fs::read_dir(p.join("src"))
        .unwrap()
        .map(|f| f.unwrap().file_name())
        .collect();
    assert_eq!(names, ["old"]);
    assert_eq!(
        read(p, "src/old/main.py"),
        "name = \"old\"\n\n\n\nrun()\nmine()\n"
    );
    assert_eq!(tpl3k(p, &["sync"]), "Up to date.\n");
}

#[cfg(unix)]
#[test]
fn a_moved_link_keeps_its_content() {
    let dir = tempfile::tempdir().unwrap();
    let p = &project_with_a_package(dir.path());
    fs::rename(p.join("src/Old/main.py"), p.join("shared.py")).unwrap();
    std::os::unix::fs::symlink("../../shared.py", p.join("src/Old/main.py")).unwrap();
    rename_package(p, "a/b");
    tpl3k(p, &["sync"]);
    assert!(read(p, "src/a/b/main.py").ends_with("mine()\n"));
    assert!(read(p, "shared.py").ends_with("mine()\n"));
    assert!(!p.join("src/Old").exists());
}

#[test]
fn the_template_changes_the_case_of_a_name() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    fs::create_dir_all(d.join("tpl/.tpl3k")).unwrap();
    fs::create_dir_all(d.join("tpl/template")).unwrap();
    let spec = "[template]\nname = \"t\"\n";
    fs::write(d.join("tpl/.tpl3k/template.toml"), spec).unwrap();
    fs::write(d.join("tpl/template/Readme.md"), "1\n").unwrap();
    let p = &d.join("proj");
    fs::create_dir(p).unwrap();
    tpl3k(p, &["init", "../tpl"]);

    fs::remove_file(d.join("tpl/template/Readme.md")).unwrap();
    fs::write(d.join("tpl/template/README.md"), "2\n").unwrap();
    tpl3k(p, &["sync"]);
    assert_eq!(read(p, "README.md"), "2\n");
    let names: Vec<_> = fs::read_dir(p)
        .unwrap()
        .map(|f| f.unwrap().file_name())
        .filter(|f| f != ".tpl3k")
        .collect();
    assert_eq!(names, ["README.md"]);
    assert_eq!(tpl3k(p, &["sync"]), "Up to date.\n");
}

#[test]
fn hooks_run_after_a_sync_that_writes() {
    let dir = tempfile::tempdir().unwrap();
    let (tpl, project) = (dir.path().join("tpl"), dir.path().join("project"));
    fs::create_dir_all(tpl.join("template")).unwrap();
    fs::create_dir_all(tpl.join(".tpl3k")).unwrap();
    fs::create_dir_all(project.join(".tpl3k")).unwrap();
    let spec = "[template]\nname = \"t\"\nmessage_after_generate = \"Next: {{ word }}\"\n[questions.word]\ntype = \"string\"\n\
                [[hooks]]\ncommand = \"echo first> first.txt\"\non = \"generate\"\n\
                [[hooks]]\ncommand = \"echo {{ word }}>> log.txt\"\n\
                [[hooks]]\ncommand = \"echo never> never.txt\"\nwhen = \"{{ false }}\"\n";
    fs::write(tpl.join(".tpl3k/template.toml"), spec).unwrap();
    fs::write(tpl.join("template/a.txt"), "1\n").unwrap();
    let manifest = "[[layers]]\nsrc = \"../tpl\"\n[layers.answers]\nword = \"synced\"\n";
    fs::write(project.join(".tpl3k/project.toml"), manifest).unwrap();
    let run = |args: &[&str], code: i32| {
        let out = Command::cargo_bin("tpl3k")
            .unwrap()
            .current_dir(&project)
            .env("XDG_CONFIG_HOME", dir.path().join("config"))
            .args(args)
            .assert()
            .code(code);
        String::from_utf8(out.get_output().stdout.clone()).unwrap()
    };

    // Not trusted: nothing written.
    run(&["sync"], 1);
    assert!(!project.join("a.txt").exists());
    let out = run(&["diff"], 0);
    assert!(
        out.contains("command   tpl, hook: echo synced>> log.txt\n"),
        "{out}"
    );

    let out = run(&["--trust", "sync"], 0);
    assert!(out.contains("run       echo first> first.txt\n"), "{out}");
    assert_eq!(read(&project, "first.txt").trim(), "first");
    assert_eq!(read(&project, "log.txt").trim(), "synced");
    assert!(!project.join("never.txt").exists());
    assert!(out.ends_with("\nNext: synced\n"), "{out}");

    // Nothing written: no hook, and no trust needed.
    assert_eq!(run(&["sync"], 0), "Up to date.\n");

    // A new version of the file: the sync hooks only.
    fs::write(tpl.join("template/a.txt"), "2\n").unwrap();
    fs::remove_file(project.join("first.txt")).unwrap();
    let out = run(&["--trust", "sync"], 0);
    assert!(!out.contains("Next:"), "{out}");
    assert!(!project.join("first.txt").exists());
    let log = read(&project, "log.txt");
    assert_eq!(
        log.lines().map(str::trim).collect::<Vec<_>>(),
        ["synced", "synced"]
    );
}

#[test]
fn a_file_includes_and_imports_the_template_parts() {
    let dir = tempfile::tempdir().unwrap();
    let (tpl, project) = (dir.path().join("tpl"), dir.path().join("project"));
    fs::create_dir_all(tpl.join("template")).unwrap();
    fs::create_dir_all(tpl.join(".tpl3k/includes/ci")).unwrap();
    fs::create_dir_all(project.join(".tpl3k")).unwrap();
    fs::write(
        tpl.join(".tpl3k/template.toml"),
        "[template]\nname = \"t\"\n",
    )
    .unwrap();
    fs::write(
        tpl.join(".tpl3k/includes/ci/steps.yml"),
        "    - run: \"setup\"\n",
    )
    .unwrap();
    let macros = "{% macro job(name) %}  {{ name }}:\n{% include \"ci/steps.yml\" %}{% endmacro %}";
    fs::write(tpl.join(".tpl3k/includes/jobs.j2"), macros).unwrap();
    let ci = "{% import \"jobs.j2\" as j %}jobs:\n{{ j.job(\"test\") }}{{ j.job(\"lint\") }}";
    fs::write(tpl.join("template/ci.yml.j2"), ci).unwrap();
    // Not text: left out, never an error.
    fs::write(tpl.join(".tpl3k/includes/.DS_Store"), [0xff, 0xfe, 0]).unwrap();
    fs::write(
        project.join(".tpl3k/project.toml"),
        "[[layers]]\nsrc = \"../tpl\"\n",
    )
    .unwrap();
    tpl3k(&project, &["sync"]);
    let steps = "    - run: \"setup\"\n";
    assert_eq!(
        read(&project, "ci.yml"),
        format!("jobs:\n  test:\n{steps}  lint:\n{steps}")
    );
    // Never generated themselves.
    assert!(!project.join("jobs").exists() && !project.join("ci").exists());
}

/// A `.tpl3k` that is a link would read the parts from elsewhere.
#[cfg(unix)]
#[test]
fn a_template_whose_tpl3k_is_a_link_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (tpl, project, elsewhere) = (
        dir.path().join("tpl"),
        dir.path().join("project"),
        dir.path().join("elsewhere"),
    );
    fs::create_dir_all(tpl.join("template")).unwrap();
    fs::create_dir_all(elsewhere.join("includes")).unwrap();
    fs::create_dir_all(project.join(".tpl3k")).unwrap();
    fs::write(
        elsewhere.join("template.toml"),
        "[template]\nname = \"t\"\n",
    )
    .unwrap();
    fs::write(elsewhere.join("includes/secret"), "secret").unwrap();
    std::os::unix::fs::symlink(&elsewhere, tpl.join(".tpl3k")).unwrap();
    fs::write(tpl.join("template/a.j2"), "{% include \"secret\" %}").unwrap();
    fs::write(
        project.join(".tpl3k/project.toml"),
        "[[layers]]\nsrc = \"../tpl\"\n",
    )
    .unwrap();
    tpl3k_code(&project, &["sync"], 1);
    assert!(!project.join("a").exists());
}

/// With `TPL3K_SECRET_TOKEN`, when given.
fn with_token(dir: &Path, token: Option<&str>, args: &[&str], code: i32) -> String {
    let mut cmd = Command::cargo_bin("tpl3k").unwrap();
    cmd.current_dir(dir)
        .args(args)
        .env_remove("TPL3K_SECRET_TOKEN");
    if let Some(token) = token {
        cmd.env("TPL3K_SECRET_TOKEN", token);
    }
    let out = cmd.assert().code(code);
    let out = out.get_output();
    String::from_utf8_lossy(&[&out.stdout[..], &out.stderr[..]].concat()).into_owned()
}

#[test]
fn a_secret_comes_from_the_environment_and_is_never_stored() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    fs::create_dir_all(d.join("tpl/.tpl3k")).unwrap();
    fs::create_dir_all(d.join("tpl/template")).unwrap();
    fs::write(
        d.join("tpl/.tpl3k/template.toml"),
        "[template]\nname = \"t\"\n[questions.token]\ntype = \"string\"\nsecret = true\nvalidate = \"^s\"\n",
    )
    .unwrap();
    fs::write(d.join("tpl/template/.env.j2"), "TOKEN={{ token }}\n").unwrap();
    let p = d.join("p");
    fs::create_dir_all(&p).unwrap();
    with_token(&p, Some("s3cr3t"), &["init", "../tpl"], 0);
    assert_eq!(read(&p, ".env"), "TOKEN=s3cr3t\n");
    // Nowhere but the file it renders: not the manifest, the lock nor the cache.
    let stored = walkdir(&p.join(".tpl3k"));
    assert!(!stored.iter().any(|c| c.contains("s3cr3t")), "{stored:?}");
    assert!(with_token(&p, Some("s3cr3t"), &["sync", "--no-input"], 0).contains("Up to date."));
    // Unknown without a terminal: refused, never its default, which would replace it.
    let out = with_token(&p, None, &["sync", "--no-input"], 1);
    assert!(out.contains("TPL3K_SECRET_TOKEN"), "{out}");
    assert_eq!(read(&p, ".env"), "TOKEN=s3cr3t\n");
    // Refused, never shown: a CI's log keeps it.
    let out = with_token(&p, Some("zzq9"), &["sync", "--no-input"], 1);
    assert!(
        out.contains("the secret does not match") && !out.contains("zzq9"),
        "{out}"
    );
    // Changed, the file untouched: written again.
    with_token(&p, Some("s2"), &["sync", "--no-input"], 0);
    assert_eq!(read(&p, ".env"), "TOKEN=s2\n");
    // The lock shows another hash, nothing to guess the secret from (#242); this machine
    // knows the real one.
    let lock = read(&p, ".tpl3k/project.lock");
    assert!(
        !lock.contains(&tpl3k_core::plan::hash(b"TOKEN=s2\n")),
        "{lock}"
    );
    let out = with_token(&p, None, &["status"], 0);
    assert!(out.contains("1 generated files, 1 unchanged."), "{out}");
    fs::write(p.join(".env"), "TOKEN=s2\nX=1\n").unwrap();
    assert!(with_token(&p, None, &["status"], 0).contains("changed   .env"));
    fs::write(p.join(".env"), "TOKEN=s2\n").unwrap();
    // Never an --answer nor in the manifest, which is committed.
    let shared = read(&p, ".tpl3k/project.toml").replace("[shared]", "[shared]\ntoken = \"x\"");
    fs::write(p.join(".tpl3k/project.toml"), &shared).unwrap();
    with_token(&p, Some("s3cr3t"), &["sync", "--no-input"], 1);
    let q = d.join("q");
    fs::create_dir_all(&q).unwrap();
    for no_sync in ["--no-input", "--no-sync"] {
        let args = ["init", "../tpl", "-a", "token=x", no_sync];
        let out = with_token(&q, Some("s3cr3t"), &args, 1);
        assert!(out.contains("TPL3K_SECRET_TOKEN"), "{out}");
        assert!(!q.join(".tpl3k/project.toml").exists());
    }
}

/// Every file's text under `dir`.
fn walkdir(dir: &Path) -> Vec<String> {
    let mut texts = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            texts.extend(walkdir(&path));
        } else {
            texts.push(String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned());
        }
    }
    texts
}

use assert_cmd::Command;

#[test]
fn init_writes_a_valid_manifest_once() {
    let dir = tempfile::tempdir().unwrap();
    let tpl3k = || {
        let mut cmd = Command::cargo_bin("tpl3k").unwrap();
        cmd.current_dir(dir.path());
        cmd
    };
    // Without a template: the manifest only (with one, init syncs: tests/sync.rs).
    tpl3k().arg("init").assert().success();
    let text = std::fs::read_to_string(dir.path().join(".tpl3k/project.toml")).unwrap();
    let manifest = tpl3k_core::model::ManifestFile::parse(&text).unwrap();
    assert!(manifest.manifest().layers.is_empty());
    assert!(!dir.path().join(".tpl3k/project.lock").exists());
    assert_eq!(manifest.to_string(), text);

    // A second init leaves the manifest alone.
    tpl3k().arg("init").assert().failure().code(1);
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".tpl3k/project.toml")).unwrap(),
        text
    );
}

#[test]
fn no_sync_writes_the_questions_only() {
    let dir = tempfile::tempdir().unwrap();
    let template = |name: &str, questions: &str| {
        let t = dir.path().join(name);
        std::fs::create_dir_all(t.join(".tpl3k")).unwrap();
        std::fs::create_dir_all(t.join("template")).unwrap();
        let spec = format!("[template]\nname = \"{name}\"\n{questions}");
        std::fs::write(t.join(".tpl3k/template.toml"), spec).unwrap();
        std::fs::write(t.join(format!("template/{name}.txt.j2")), "{{ who }}\n").unwrap();
    };
    template("a", "[questions.who]\ntype = \"string\"\n");
    template("b", "[questions.who]\ntype = \"string\"\ndefault = \"b\"\n");
    let run = |args: &[&str], code: i32| {
        let mut cmd = Command::cargo_bin("tpl3k").unwrap();
        cmd.current_dir(dir.path()).args(["--project", "p"]);
        cmd.args(args).assert().code(code);
    };
    let project = dir.path().join("p");
    let manifest = project.join(".tpl3k/project.toml");

    // A template that cannot be read: no manifest.
    run(&["init", "missing", "--no-sync"], 1);
    assert!(!manifest.exists());

    run(&["init", "a", "--no-sync"], 0);
    run(&["add", "b", "--no-sync"], 0);
    run(&["init", "a", "--no-sync"], 1);
    let text = std::fs::read_to_string(&manifest).unwrap();
    assert!(text.contains("# who =  # required: string\n"), "{text}");
    assert!(text.contains("# who = \"b\"\n"), "{text}");
    assert!(!project.join(".tpl3k/project.lock").exists());
    assert!(!project.join("a.txt").exists());

    // The required one is still missing, then answered.
    run(&["sync", "--no-input"], 1);
    let text = text.replace("# who =  #", "who = \"me\"  #");
    std::fs::write(&manifest, text).unwrap();
    run(&["sync", "--no-input"], 0);
    let read = |f: &str| std::fs::read_to_string(project.join(f)).unwrap();
    assert_eq!(
        (read("a.txt"), read("b.txt")),
        ("me\n".into(), "b\n".into())
    );
}

#[test]
fn refused_answers_write_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "t/.tpl3k/template.toml",
        "[template]\nname = \"t\"\n\
         [questions.ci]\ntype = \"string\"\ndefault = \"github\"\n\
         [[checks]]\nwhen = \"{{ ci == 'no' }}\"\nerror = \"not {{ ci }}\"\n",
    );
    write("t/template/a.txt.j2", "{{ ci }}\n");
    let run = |args: &[&str], code: i32| {
        let mut cmd = Command::cargo_bin("tpl3k").unwrap();
        cmd.current_dir(dir.path()).args(["--project", "p"]);
        let out = cmd.args(args).assert().code(code);
        String::from_utf8(out.get_output().stderr.clone()).unwrap()
    };
    run(&["init", "t"], 0);
    let read = |f: &str| std::fs::read_to_string(dir.path().join("p").join(f)).unwrap();
    let before = (read("a.txt"), read(".tpl3k/project.lock"));
    let manifest = dir.path().join("p/.tpl3k/project.toml");
    std::fs::write(
        &manifest,
        read(".tpl3k/project.toml") + "[layers.answers]\nci = \"no\"\n",
    )
    .unwrap();
    let err = run(&["sync"], 1);
    assert!(err.contains("- not no"), "{err}");
    assert_eq!((read("a.txt"), read(".tpl3k/project.lock")), before);
}

#[test]
fn answers_on_the_command_line_for_init_and_add() {
    let dir = tempfile::tempdir().unwrap();
    let template = |name: &str| {
        let t = dir.path().join(name);
        std::fs::create_dir_all(t.join(".tpl3k")).unwrap();
        std::fs::create_dir_all(t.join("template")).unwrap();
        let spec = format!(
            "[template]\nname = \"{name}\"\n\
             [questions.who]\ntype = \"string\"\n\
             [questions.port]\ntype = \"int\"\n\
             [questions.ci]\ntype = \"bool\"\ndefault = false\n"
        );
        std::fs::write(t.join(".tpl3k/template.toml"), spec).unwrap();
        let text = "{{ who }} {{ port }} {{ ci }}\n";
        std::fs::write(t.join(format!("template/{name}.txt.j2")), text).unwrap();
    };
    template("a");
    template("b");
    template("c");
    // No terminal in a test: an answer missing is an error, never a prompt.
    let run = |args: &[&str], code: i32| {
        let mut cmd = Command::cargo_bin("tpl3k").unwrap();
        cmd.current_dir(dir.path()).args(["--project", "p"]);
        let out = cmd.args(args).assert().code(code);
        String::from_utf8(out.get_output().stderr.clone()).unwrap()
    };
    let project = dir.path().join("p");
    let read = |path: &str| std::fs::read_to_string(project.join(path)).unwrap();

    // Read as TOML: 8080 an integer, true a bool.
    run(
        &[
            "init",
            "a",
            "-a",
            "who=me",
            "--answer",
            "port=8080",
            "-a",
            "ci=true",
        ],
        0,
    );
    assert_eq!(read("a.txt"), "me 8080 True\n");

    // From a file, --answer winning over it.
    let file = dir.path().join("answers.toml");
    std::fs::write(&file, "who = 3.10\nport = 1\n").unwrap();
    let file = file.to_string_lossy();
    run(&["add", "b", "--answers-file", &file, "-a", "port=2"], 0);
    // A float is its text, as with --answer: a choice "3.10" stays "3.10".
    assert_eq!(read("b.txt"), "3.10 2 False\n");

    // --no-sync: the answers in place of their commented questions.
    run(
        &["add", "c", "--no-sync", "-a", "who = you", "-a", "port=3"],
        0,
    );
    let manifest = read(".tpl3k/project.toml");
    assert!(manifest.contains("who = \"you\""), "{manifest}");
    assert!(!manifest.contains("# who ="), "{manifest}");

    // Not <key>=<value>, or nothing to answer.
    let err = run(&["add", "c", "--name", "d", "-a", "who"], 1);
    assert!(err.contains("expected <key>=<value>"), "{err}");
    let err = run(&["init", "-a", "who=x"], 1);
    assert!(err.contains("give its source"), "{err}");
}

#[test]
fn several_templates_at_init() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["a", "b"] {
        let t = dir.path().join(name);
        std::fs::create_dir_all(t.join(".tpl3k")).unwrap();
        std::fs::create_dir_all(t.join("template")).unwrap();
        let spec = format!(
            "[template]\nname = \"{name}\"\n\
             [questions.who]\ntype = \"string\"\n\
             [questions.port]\ntype = \"int\"\ndefault = 1\n"
        );
        std::fs::write(t.join(".tpl3k/template.toml"), spec).unwrap();
        let text = "{{ who }} {{ port }}\n";
        std::fs::write(t.join(format!("template/{name}.txt.j2")), text).unwrap();
    }
    let run = |project: &str, args: &[&str], code: i32| {
        let mut cmd = Command::cargo_bin("tpl3k").unwrap();
        cmd.current_dir(dir.path()).args(["--project", project]);
        let out = cmd.args(args).assert().code(code);
        String::from_utf8(out.get_output().stderr.clone()).unwrap()
    };
    let read = |path: &str| std::fs::read_to_string(dir.path().join(path)).unwrap();

    // <key> in [shared], <layer>.<key> and a file's table named as a layer that layer's.
    let file = dir.path().join("answers.toml");
    std::fs::write(&file, "[b]\nwho = 3.10\n").unwrap();
    let file = file.to_string_lossy();
    let args = ["init", "a", "b", "-a", "who=me", "-a", "a.port=2"];
    run("p", &[&args[..], &["--answers-file", &file]].concat(), 0);
    assert_eq!(read("p/a.txt"), "me 2\n");
    assert_eq!(read("p/b.txt"), "3.10 1\n");
    let manifest = read("p/.tpl3k/project.toml");
    assert!(manifest.contains("[shared]\nwho = \"me\""), "{manifest}");

    // The same name twice: refused, nothing created.
    let err = run("q", &["init", "a", "a"], 1);
    assert!(err.contains("declared twice"), "{err}");
    assert!(!dir.path().join("q").exists());

    // --no-sync: each template's questions.
    run("r", &["init", "a", "b", "--no-sync"], 0);
    let manifest = read("r/.tpl3k/project.toml");
    assert_eq!(manifest.matches("# who =").count(), 2, "{manifest}");
}

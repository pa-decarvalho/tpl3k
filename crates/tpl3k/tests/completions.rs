use assert_cmd::Command;

#[test]
fn prints_a_script_for_each_shell() {
    for shell in ["bash", "elvish", "fish", "powershell", "zsh"] {
        let mut cmd = Command::cargo_bin("tpl3k").unwrap();
        let out = cmd.args(["completions", shell]).assert().success();
        let script = String::from_utf8_lossy(&out.get_output().stdout).into_owned();
        assert!(
            script.contains("upgrade") && script.contains("no-input"),
            "{shell}"
        );
    }
}

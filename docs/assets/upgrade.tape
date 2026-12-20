# `mise run vhs:demo` makes upgrade.gif: tpl3k upgrade, a layer from 1.0.0 to its latest
# release, its new question in the screen; the project's other layer in its own tab.
Output docs/assets/upgrade.gif
Require tpl3k

Set Shell bash
Set FontSize 15
Set Width 1280
Set Height 600
Set Padding 12
Set Theme "Dracula"
Set TypingSpeed 45ms

# A project whose CI layer is at 1.0.0, its range ^1.0.0 (a release given to add is pinned); a step that fails never shows the prompt, and Wait
# fails the task.
Hide
Type "cd $(mktemp -d) && export PS1='$ '"
Enter
Type `tpl3k --trust init gh:pa-decarvalho/tpl3k-template-example --project my-app -a project_name=my-app </dev/null >/dev/null && cd my-app && tpl3k --trust add gh:pa-decarvalho/tpl3k-template-example-ci --version 1.0.0 </dev/null >/dev/null && sed -i.bak 's/^version = "1.0.0"/version = "^1.0.0"/' .tpl3k/project.toml && rm .tpl3k/project.toml.bak && git add -A && git commit -qm init && clear || sleep 999`
Enter
Wait+Line@120s /^\$\s*$/
Show

Type "tpl3k --trust upgrade"
Sleep 500ms
Enter
Wait+Screen@60s /QUESTIONS/
Sleep 2s

# Every layer in its tab: Tab to the CI one.
Tab
Sleep 1s

# lint, the question 1.1.0 added, under project_name, ci_platform and coverage
Down 3
Sleep 600ms
Enter
Sleep 1s

Ctrl+S
Wait+Line@60s /^\$\s*$/
Sleep 2s

Type "git status --short"
Sleep 400ms
Enter
Sleep 3s

# `mise run vhs:demo` makes upgrade.gif: tpl3k upgrade of a layer from 1.0.0 to 1.1.0, its new
# question in the screen.
Output docs/assets/upgrade.gif
Require tpl3k

Set Shell bash
Set FontSize 15
Set Width 1280
Set Height 600
Set Padding 12
Set Theme "Dracula"
Set TypingSpeed 45ms

# A project whose CI layer is at 1.0.0.
Hide
Type "cd $(mktemp -d) && export PS1='$ '"
Enter
Type "tpl3k --trust init gh:pa-decarvalho/tpl3k-template-example gh:pa-decarvalho/tpl3k-template-example-ci --project my-app -a project_name=my-app </dev/null >/dev/null 2>&1"
Enter
Type `cd my-app && sed -i.bak 's/"^1.1.0"/"1.0.0"/' .tpl3k/project.toml && tpl3k --trust sync </dev/null >/dev/null 2>&1`
Enter
Type `sed -i.bak 's/"1.0.0"/"^1.0.0"/' .tpl3k/project.toml && rm .tpl3k/project.toml.bak && git add -A && git commit -qm init && clear`
Enter
Sleep 12s
Show

Type "tpl3k --trust upgrade tpl3k-template-example-ci"
Sleep 500ms
Enter
Sleep 5s

# lint, the question 1.1.0 added
Down 2
Sleep 600ms
Enter
Sleep 1s

Ctrl+S
Sleep 6s

Type "git status --short"
Sleep 400ms
Enter
Sleep 3s

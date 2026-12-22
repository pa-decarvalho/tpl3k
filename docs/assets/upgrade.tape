# `mise run vhs:demo` makes upgrade.gif: tpl3k upgrade, tpl3k-template-base from 0.1.0 to its
# latest release, its new question in the screen; the project's other layer in its own tab.
Output docs/assets/upgrade.gif
Require tpl3k

Set Shell bash
Set FontSize 15
Set Width 1280
Set Height 600
Set Padding 12
Set Theme "Dracula"
Set TypingSpeed 45ms

# A project whose base layer is at 0.1.0, its range then ">=0.1, <1"; a step that fails never
# shows the prompt, and Wait fails the task.
Hide
Type "cd $(mktemp -d) && export PS1='$ '"
Enter
Type `mkdir -p my-app/.tpl3k && cd my-app && printf '[[layers]]\nsrc = "https://github.com/pa-decarvalho/tpl3k-template-base.git"\nversion = "0.1.0"\n\n[[layers]]\nsrc = "https://github.com/pa-decarvalho/tpl3k-template-python.git"\nversion = "^0.1.0"\n' > .tpl3k/project.toml && tpl3k sync --no-input >/dev/null && sed -i.bak 's/^version = "0.1.0"/version = ">=0.1, <1"/' .tpl3k/project.toml && rm .tpl3k/project.toml.bak && git init -q && git add -A && git commit -qm init && clear || sleep 999`
Enter
Wait+Line@120s /^\$\s*$/
Show

Type "tpl3k upgrade"
Sleep 500ms
Enter
Wait+Screen@60s /QUESTIONS/
Sleep 2s

# docs, the question 0.2.0 added, under ci and stages: yes
Down 2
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

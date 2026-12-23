# `mise run vhs:demo` makes upgrade.gif: tpl3k upgrade of the three examples to their next
# release, its new question in the screen, its migration. The task makes the project.
Output docs/assets/upgrade.gif
Require tpl3k

Set Shell bash
Set FontSize 15
Set Width 1280
Set Height 600
Set Padding 12
Set Theme "Dracula"
Set TypingSpeed 45ms

Hide
Type "cd $DEMO/my-app && export PS1='$ ' && clear"
Enter
Show

Type "tpl3k outdated"
Sleep 400ms
Enter
Sleep 2s

Type "tpl3k --trust upgrade --latest"
Sleep 500ms
Enter
Wait+Screen@60s /QUESTIONS/
Sleep 2s

# Every layer in its tab: python's, then ci's.
Tab
Sleep 1s
Tab
Sleep 1s

# lint, the new question, under ci_platform: its default, yes
Down 1
Sleep 1.5s

Ctrl+S
Wait+Line@60s /^\$\s*$/
Sleep 2s

Type "git status --short"
Sleep 400ms
Enter
Sleep 3s

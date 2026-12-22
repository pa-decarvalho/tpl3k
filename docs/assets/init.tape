# `mise run vhs:demo` makes init.gif: tpl3k init of two templates, in the questions' screen.
# It follows the templates' latest releases: a question added there may need the keys below
# changed. A step that does not come fails the task (Wait).
Output docs/assets/init.gif
Require tpl3k

Set Shell bash
Set FontSize 15
Set Width 1280
Set Height 600
Set Padding 12
Set Theme "Dracula"
Set TypingSpeed 45ms

Hide
Type "cd $(mktemp -d) && export PS1='$ ' && clear"
Enter
Show

Type "tpl3k init gh:pa-decarvalho/tpl3k-template-base \"
Enter
Type "  gh:pa-decarvalho/tpl3k-template-python --project my-app"
Sleep 500ms
Enter
Wait+Screen@60s /QUESTIONS/
Sleep 1s

# ci: GitHub; stages: release ticked too, its questions then shown
Down 2
Sleep 400ms
Enter
Sleep 600ms
Down 2
Sleep 300ms
Space
Sleep 600ms
Enter
Sleep 800ms

# docs, the last question: yes
Down 5
Sleep 400ms
Enter
Sleep 800ms

# The second template's tab: nothing to ask
Tab
Sleep 2s

Ctrl+S
Wait+Line@60s /^\$\s*$/
Sleep 2s

Type "ls -A my-app"
Sleep 400ms
Enter
Sleep 3s

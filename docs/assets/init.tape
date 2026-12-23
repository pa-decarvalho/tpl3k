# `mise run vhs:demo` makes init.gif: tpl3k init of the three examples, in the questions' screen.
# A question added to them may need the keys below changed. A step that does not come fails the
# task (Wait).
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
Type "cd $DEMO/init && export PS1='$ ' && clear"
Enter
Show

Type "tpl3k --trust init gh:pa-decarvalho/tpl3k//examples/base \"
Enter
Type "  gh:pa-decarvalho/tpl3k//examples/python \"
Enter
Type "  gh:pa-decarvalho/tpl3k//examples/ci --project my-app -a project_name=my-app"
Sleep 500ms
Enter
Wait+Screen@60s /QUESTIONS/
Sleep 1s

# base: description, under the folder
Down
Sleep 400ms
Enter
Type "A library made by tpl3k"
Sleep 400ms
Enter
Sleep 800ms

# python: python_version, then use_click
Tab
Sleep 1.2s
Down
Sleep 400ms
Right
Sleep 600ms
Down
Sleep 400ms
Enter
Sleep 600ms

# ruff_rules: two ticked
Down 2
Sleep 400ms
Enter
Sleep 600ms
Space
Down
Sleep 300ms
Space
Sleep 600ms
Enter
Sleep 800ms

# ci: the platform
Tab
Sleep 1.2s
Enter
Sleep 600ms
Down
Sleep 400ms
Enter
Sleep 1s

Ctrl+S
Wait+Line@60s /^\$\s*$/
Sleep 2s

Type "ls -lgoA my-app"
Sleep 400ms
Enter
Sleep 3s

# Title: Answer beside the diff panel
# About: The tree still reads the question when Claude Code shows its /diff panel
Source demo/common/settings.tape
Source demo/common/start.tape

Env CAPTION "This agent rewrites the install guide"
Sleep 1s
Env KEY "Click"
Env CUE "click ashgrove-docs"
Ctrl+]
Wait+Screen /The guide now covers Homebrew/
Sleep 2s
Env CAPTION "Claude Code shows its /diff panel on the right"
Sleep 1s
Env CUE "agent c-live-e 'panel= /diff · docs/install.md +42 -18'"
Ctrl+]
Wait+Screen /docs\/install.md \+42/
Sleep 3s
Env CAPTION "Then it asks for permission"
Sleep 1s
Env CUE "agent c-live-e state=blocked kind=permission 'msg=permission prompt' 'dialog=Bash command' 'body=mkdocs build --strict' 'body=Build the docs site' 'question=Do you want to proceed?' 'choice=Yes' 'choice=No'"
Ctrl+]
Wait+Screen /Esc to cancel/
Sleep 3s
Env CAPTION "Alt t opens the tree, and / finds the agent"
Sleep 1s
Alt+t
Wait+Screen /2 need you/
Sleep 1s
Type "/install"
Wait+Screen /1 of/
Enter
Sleep 1.5s
Env CAPTION "The preview shows its question, without the panel"
Env ZOOM "preview"
Wait+Screen /→ answer/
Sleep 3.5s
Env CAPTION "The right arrow opens the question in the tree"
Sleep 1.5s
Right
Wait+Screen /enter or 1-9 answer/
Env ZOOM "cells 3 88 14 -10"
Sleep 3s
Env CAPTION "1 answers Yes"
Env ZOOM "cells 3 88 14 -10"
Sleep 1s
Type "1"
Wait+Screen /answered "Yes"/
Sleep 1s
Env CAPTION "The agent gets the answer, and works again"
Env ZOOM "tree"
Wait+Screen /working: Running the command/
Sleep 3.5s

Source demo/common/stop.tape

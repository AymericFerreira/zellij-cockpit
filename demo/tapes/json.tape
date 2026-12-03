# Title: The tree as JSON
# About: Ask what waits for you from a script, or from your phone
Source demo/common/settings.tape
Source demo/common/start-shell.tape

Env CAPTION "cockpit-tree --json prints the tree as JSON"
Sleep 1.5s
Type@60ms "cockpit-tree --json | jq -c '.repos[] | {name, state, pane_count}'"
Sleep 500ms
Enter
Wait+Screen /ashgrove-docs.*idle/
Env ZOOM "cells 0 0 5 100"
Sleep 3.5s
Env CAPTION "With --questions, it reads the question each waiting agent shows"
Sleep 1s
Type@60ms `cockpit-tree --json --questions | jq '.panes[] | select(.state == "needs_you") | .question'`
Sleep 500ms
Enter
Wait+Screen /"selected": 1/
Env ZOOM "shell"
Sleep 4.5s

Source demo/common/stop-shell.tape

# Title: Answer from the tree
# About: Reply to an agent's permission question without leaving the tree
Source demo/common/settings.tape
Source demo/common/start.tape

Env CAPTION "Alt t opens the tree"
Sleep 1.5s
Alt+t
Wait+Screen /5 agents · 1 needs you/
Sleep 2s
Env CAPTION "This agent waits for your permission"
Env ZOOM "tree"
Sleep 3.5s
Env CAPTION "The preview shows its question"
Env ZOOM "preview"
Sleep 3.5s
Env CAPTION "The right arrow opens the question in the tree"
Sleep 1.5s
Right
Wait+Screen /enter or 1-9 answer/
Env ZOOM "cells 3 88 14 -10"
Sleep 3s
Env CAPTION "Pick a choice with the arrows, then Enter"
Env ZOOM "cells 3 88 14 -10"
Sleep 1s
Down
Sleep 1s
Up
Sleep 1s
Enter
Wait+Screen /answered "Yes"/
Sleep 1s
Env CAPTION "The agent gets the answer, and works again"
Env ZOOM "tree"
Wait+Screen /working: Running the command/
Sleep 3.5s

Source demo/common/stop.tape

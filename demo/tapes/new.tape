# Title: Start a new conversation
# About: A new Claude Code tab in the repo you pick, in one key
Source demo/common/settings.tape
Source demo/common/start.tape

Env CAPTION "Alt t opens the tree"
Sleep 1.5s
Alt+t
Wait+Screen /5 agents · 1 needs you/
Sleep 1.5s
Env CAPTION "Select any row of a repo"
Sleep 1s
Down 7
Env ZOOM "tree"
Sleep 3s
Env CAPTION "n opens a new tab with a new Claude Code, in that repo"
Sleep 1.5s
Type "n"
Wait+Screen /new conversation/
Sleep 1s
Env ZOOM "cells 0 0 6 90"
Sleep 4s

Source demo/common/stop.tape

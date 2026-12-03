# Title: Resume a past conversation
# About: Pick up an older Claude Code conversation of a repo, in a new tab
Source demo/common/settings.tape
Source demo/common/start.tape

Env CAPTION "Alt t opens the tree"
Sleep 1.5s
Alt+t
Wait+Screen /5 agents · 1 needs you/
Sleep 2s
Env CAPTION "R lists the past conversations of the selected repo"
Sleep 1.5s
Type "R"
Wait+Screen /Move auth tokens to the keyring/
Env ZOOM "popup-top"
Sleep 3.5s
Env CAPTION "Newest first, with their titles. Running ones are left out"
Env ZOOM "popup-top"
Sleep 3.5s
Env CAPTION "Enter resumes it in a new tab"
Env ZOOM "popup-top"
Sleep 1s
Down
Sleep 1.5s
Enter
Wait+Screen /resumed conversation c-21bd/
Sleep 1s
Env ZOOM "cells 0 0 6 90"
Sleep 3.5s

Source demo/common/stop.tape

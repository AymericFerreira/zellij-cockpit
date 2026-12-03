# Title: The zellij basics
# About: Cockpit lives in zellij. A few keys move you between tabs and panes
Source demo/common/settings.tape
Source demo/common/start.tape

Env CAPTION "Cockpit runs inside zellij, which splits one terminal into tabs and panes"
Sleep 4s
Env CAPTION "The bottom bar lists zellij's keys"
Env ZOOM "status"
Sleep 3.5s
Env CAPTION "Ctrl t switches to tab mode, and the bar shows its keys"
Env ZOOM "status"
Sleep 1.5s
Ctrl+t
Sleep 3s
Env CAPTION "n opens a new tab"
Sleep 1s
Type "n"
Sleep 3s
Env CAPTION "Ctrl t, then r, renames the tab"
Env ZOOM "tabs"
Sleep 1.5s
Ctrl+t
Sleep 700ms
Type "r"
Sleep 700ms
Type "notes"
Sleep 500ms
Enter
Wait+Screen /notes/
Sleep 2.5s
Env CAPTION "In tab mode, the arrows go to the other tabs"
Env ZOOM "tabs"
Sleep 1.5s
Ctrl+t
Sleep 1s
Left
Sleep 1.5s
Left
Sleep 1.5s
Right
Sleep 1.5s
Right
Sleep 1s
Enter
Sleep 2s
Env CAPTION "Ctrl p switches to pane mode"
Env ZOOM "status"
Sleep 1.5s
Ctrl+p
Sleep 3s
Env CAPTION "r opens a pane on the right, d one below"
Sleep 1s
Type "r"
Sleep 2s
Ctrl+p
Sleep 700ms
Type "d"
Sleep 3s
Env CAPTION "In pane mode, the arrows move between panes"
Sleep 1s
Ctrl+p
Sleep 1s
Up
Sleep 1.5s
Left
Sleep 1.5s
Right
Sleep 1s
Escape
Sleep 2s
Env CAPTION "Ctrl p, then x, closes a pane"
Sleep 1s
Ctrl+p
Sleep 700ms
Type "x"
Sleep 3s
Env CAPTION "Ctrl t, then x, closes the tab and its panes"
Env ZOOM "tabs"
Sleep 1s
Ctrl+t
Sleep 700ms
Type "x"
Sleep 3.5s

Source demo/common/stop.tape

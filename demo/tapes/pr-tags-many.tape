# Title: Several PRs in one pane
# About: When an agent opens more than one PR, each one gets its own tag
Source demo/common/settings.tape
Source demo/common/start.tape

Env CAPTION "This agent has PR #482 open"
Env ZOOM "left-frame"
Sleep 3.5s
Env CAPTION "It opens a second PR, #490"
Env ZOOM "left-frame"
Sleep 1s
Env CUE "tag 'Retry uploads' copperfox-api 490 ci=PENDING"
Ctrl+]
Wait+Screen /#490 CI…/
Sleep 3s
Env CAPTION "Each PR updates on its own: CI fails on #490"
Env ZOOM "left-frame"
Sleep 1s
Env CUE "pr 490 ci=FAILURE"
Ctrl+]
Wait+Screen /#490 CI✗/
Sleep 3s
Env CAPTION "and #482 is approved, and ready to merge"
Env ZOOM "left-frame"
Sleep 1s
Env CUE "pr 482 ci=SUCCESS review=APPROVED"
Ctrl+]
Wait+Screen /#482 CI✓ ✓ready/
Sleep 3.5s
Env CAPTION "The tree lists each PR on its own row"
Sleep 1s
Alt+t
Wait+Screen /PR #490/
Env ZOOM "tree"
Sleep 4.5s

Source demo/common/stop.tape

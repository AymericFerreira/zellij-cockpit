# Title: PR notifications
# About: A small script of yours runs when a PR changes, for example to ping your phone
Source demo/common/settings.tape
Source demo/common/start.tape

Env CAPTION "When a PR changes, cockpit-pr runs your notify hook"
Sleep 3.5s
Env CAPTION "Here, the hook writes each event to a file. A new pane shows it"
Sleep 1.5s
Alt+n
Sleep 1.5s
Type "tail -f ~/pr-events.log"
Sleep 500ms
Enter
Sleep 2s
Env CAPTION "CI fails on PR #482"
Sleep 1s
Env CUE "pr 482 ci=FAILURE threads=2"
Ctrl+]
Wait+Screen /ci_failed/
Sleep 3s
Env CAPTION "CI passes on PR #131"
Sleep 1s
Env CUE "pr 131 ci=SUCCESS"
Ctrl+]
Wait+Screen /ci_passed/
Sleep 3s
Env CAPTION "PR #57 is merged"
Sleep 1s
Env CUE "pr 57 state=MERGED ci=SUCCESS review=APPROVED"
Ctrl+]
Wait+Screen /merged  /
Sleep 3.5s

Source demo/common/stop.tape

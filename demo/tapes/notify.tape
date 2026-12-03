# Title: PR notifications
# About: A small script of yours runs when a PR changes, for example to ping your phone
Source demo/common/settings.tape
Source demo/common/start.tape

Env CAPTION "When a PR changes, cockpit-pr runs your notify hook"
Sleep 3.5s
Env CAPTION "The hook is a small script. This one sends the message to your phone"
Sleep 1.5s
Alt+n
Sleep 1.5s
Type "cat ~/.config/zellij-cockpit/notify"
Sleep 500ms
Enter
Wait+Screen /ntfy\.sh/
Sleep 4s
Env CAPTION "CI fails on PR #482"
Sleep 1s
Env CUE "pr 482 ci=FAILURE threads=2"
Ctrl+]
Wait+Screen /#482 CI✗/
Env PHONE "PR #482 in copperfox-api: CI failed"
Sleep 5s
Env CAPTION "PR #57, in another tab, is merged"
Sleep 1s
Env CUE "pr 57 state=MERGED ci=SUCCESS review=APPROVED"
Ctrl+]
Sleep 1s
Env PHONE "PR #57 in driftnote-cli: merged"
Sleep 5s
Env CAPTION "Each event comes as JSON, so a script can pick what it sends"
Sleep 3.5s

Source demo/common/stop.tape

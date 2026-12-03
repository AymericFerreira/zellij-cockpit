# n opens a new tab with a new Claude Code conversation in the row's repo.
Source demo/common/settings.tape
Source demo/common/start.tape

Sleep 1.5s
Down 7
Sleep 1.5s
Type "n"
Wait+Screen /new conversation/
Sleep 3s

Source demo/common/stop.tape

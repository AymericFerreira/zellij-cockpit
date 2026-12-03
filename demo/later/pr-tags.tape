# A pane that opened a PR shows it in its name, with CI, review and
# comment badges. Alt+j moves to the pane below, Alt+l to the next tab.
# A tab with one pane has no frame: the bar shows the pane's name.
Source demo/common/settings.tape
Source demo/common/start.tape

Sleep 1.5s
Down 2
Sleep 1.5s
Enter
Wait+Screen /#482 CI✓.*· Retry uploads/
Sleep 3s
Alt+j
Sleep 1.5s
Alt+l
Wait+Screen /(?m)^> Add a dark mode/
Sleep 2.5s
Alt+l
Wait+Screen /(?m)^> Let every config key/
Sleep 2.5s

Source demo/common/stop.tape

# x closes the selected pane, once you press y to confirm.
Source demo/common/settings.tape
Source demo/common/start.tape

Sleep 1.5s
Down 3
Sleep 1.5s
Type "x"
Wait+Screen /close "Dark mode for the settings page"/
Sleep 2s
Type "y"
Wait+Screen /closed "Dark mode for the settings page" and its tab mossgate-web/
Sleep 3s

Source demo/common/stop.tape

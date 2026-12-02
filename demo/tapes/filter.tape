# `/` filters the tree as you type. Esc clears the filter.
Source demo/common/settings.tape
Source demo/common/start.tape

Sleep 1.5s
Type "/"
Sleep 500ms
Type "drift"
Wait+Screen /drift\s+1 of 5/
Sleep 2s
Backspace 5
Type "copperfox"
Wait+Screen /copperfox\s+2 of 5/
Sleep 2s
Escape
Sleep 1.5s

Source demo/common/stop.tape

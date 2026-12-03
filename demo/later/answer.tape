# → answers the permission question of the selected pane, from the tree.
Source demo/common/settings.tape
Source demo/common/start.tape

Sleep 2s
Right
Wait+Screen /enter or 1-9 answer/
Sleep 2s
Down
Sleep 700ms
Up
Sleep 700ms
Enter
Wait+Screen /answered "Yes"/
Wait+Screen /working: Running the command/
Sleep 2.5s

Source demo/common/stop.tape

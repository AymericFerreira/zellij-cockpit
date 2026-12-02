# Enter jumps to the selected pane: zellij switches to its tab.
Source demo/common/settings.tape
Source demo/common/start.tape

Sleep 1.5s
Down 3
Sleep 1.5s
Enter
# The pane of the tab, not the preview of the tree: its text starts the line.
Wait+Screen /(?m)^> Add a dark mode/
Sleep 3s

Source demo/common/stop.tape

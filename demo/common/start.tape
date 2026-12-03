# Start a fresh demo and attach to it, hidden. The clip starts on the first
# tab, copperfox-api, with its two agents. `just demo` stops the demo once
# stop.tape detaches.
Hide
Type "just demo"
Enter
# The PR tag in the frame of the first pane: only zellij draws this.
Wait+Screen /┌ #482 CI✓/
# zellij draws again at the size of this terminal.
Sleep 1s
Show

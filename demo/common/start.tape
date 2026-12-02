# Start a fresh demo and attach to it, hidden. The clip starts on the tree,
# on its first row. `just demo` stops the demo once stop.tape detaches.
Hide
Type "just demo"
Enter
Wait+Screen /done, not seen yet/
# The tree draws again at the size of this terminal.
Sleep 1s
Show

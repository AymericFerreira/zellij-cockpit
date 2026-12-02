# Start a fresh demo, hidden, and open a shell in its world with a made-up
# prompt. stop-shell.tape leaves the shell, and the demo stops.
Hide
Type "just demo-start && just demo-shell; just demo-stop"
Enter
Wait+Screen /demo@cockpit/
Type "clear"
Enter
Sleep 500ms
Show

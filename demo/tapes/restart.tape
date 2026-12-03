# Title: Restart a session
# About: After a zellij restart, every Claude conversation comes back in its tab
Source demo/common/settings.tape
Source demo/common/start-shell.tape

Env CAPTION "cockpit-restart first shows its plan, and changes nothing"
Sleep 2s
Type "cockpit-restart zc-demo"
Sleep 500ms
Enter
Wait+Screen /Nothing changed/
Sleep 1s
Env CAPTION "Each tab, each pane, and the conversation it resumes"
Env ZOOM "shell"
Sleep 5s
Env CAPTION "With --go, it restarts the session and reopens them"
Sleep 4s

Source demo/common/stop-shell.tape

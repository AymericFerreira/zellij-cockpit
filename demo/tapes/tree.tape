# Title: The session tree
# About: Every agent of every session in one place, grouped by repo
Source demo/common/settings.tape
Source demo/common/start.tape

Env CAPTION "Your agents work in their own tabs"
Sleep 3s
Env CAPTION "Alt t opens the session tree over your work"
Sleep 2s
Alt+t
Wait+Screen /5 agents · 1 needs you/
Sleep 2s
Env CAPTION "Each agent, grouped by repo, with its state and its PRs"
Env ZOOM "tree"
Sleep 4.5s
Env CAPTION "The preview shows the last lines of the selected agent"
Env ZOOM "preview"
Sleep 4.5s
Env CAPTION "Move with the arrow keys"
Sleep 1s
Down
Sleep 1.5s
Down 2
Sleep 2s
Env CAPTION "Enter jumps to that agent, and the tree closes"
Sleep 2s
Enter
Wait+Screen /┌ #131 CI✗ · Dark mode/
Sleep 3s

Source demo/common/stop.tape

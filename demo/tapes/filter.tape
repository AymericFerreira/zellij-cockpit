# Title: Filter the tree
# About: Type a few letters to find one agent among many
Source demo/common/settings.tape
Source demo/common/start.tape

Env CAPTION "Alt t opens the tree"
Sleep 1.5s
Alt+t
Wait+Screen /5 agents · 1 needs you/
Sleep 2s
Env CAPTION "Press / and type: the tree keeps the agents that match"
Sleep 1.5s
Type "/"
Sleep 800ms
Type "drift"
Wait+Screen /drift\s+1 of 5/
Env ZOOM "tree"
Sleep 3.5s
Env CAPTION "The footer shows the filter, and how many agents match"
Env ZOOM "footer"
Sleep 3.5s
Env CAPTION "It matches repos, tabs, titles and PR numbers"
Sleep 1s
Backspace 5
Sleep 500ms
Type "copperfox"
Wait+Screen /copperfox\s+2 of 5/
Env ZOOM "tree"
Sleep 3.5s
Env CAPTION "Esc clears the filter"
Sleep 1s
Escape
Sleep 3s

Source demo/common/stop.tape

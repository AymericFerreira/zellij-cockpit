# Title: Close a pane from the tree
# About: Stop an agent you are done with, and close its pane
Source demo/common/settings.tape
Source demo/common/start.tape

Env CAPTION "Alt t opens the tree"
Sleep 1.5s
Alt+t
Wait+Screen /5 agents · 1 needs you/
Sleep 1.5s
Env CAPTION "Select the agent you are done with"
Sleep 1s
Down 3
Env ZOOM "tree"
Sleep 3s
Env CAPTION "x asks first, and says what closes with it"
Sleep 1s
Type "x"
Wait+Screen /close "Dark mode for the settings page"/
Env ZOOM "footer"
Sleep 4s
Env CAPTION "y closes the pane, and here its tab. Any other key keeps it"
Env ZOOM "footer"
Sleep 1.5s
Type "y"
Wait+Screen /closed "Dark mode for the settings page" and its tab mossgate-web/
Sleep 3s
Env CAPTION "The tree and the bar show one agent less"
Sleep 3.5s

Source demo/common/stop.tape

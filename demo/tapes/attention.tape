# Title: Attention on every tab
# About: See which agent needs you, without opening every tab
Source demo/common/settings.tape
Source demo/common/start.tape

Env CAPTION "Your agents work in their own tabs"
Sleep 3s
Env CAPTION "The top bar lists your tabs, with a symbol for each"
Env ZOOM "tabs"
Sleep 3.5s
Env CAPTION "A half circle: an agent in that tab is working"
Env ZOOM "tabs"
Sleep 3.5s
Env CAPTION "When driftnote-cli finishes, its half circle turns into a check mark"
Env ZOOM "tabs"
Sleep 2s
Env CUE "agent c-live-d state=done 'msg=12 tests pass' 'line=● Bash(cargo test)' 'line=  ⎿  12 passed'"
Ctrl+]
Sleep 3.5s
Env CAPTION "A check mark: the agent finished, and you have not looked yet"
Env ZOOM "tabs"
Sleep 3.5s
Env CAPTION "When an agent waits for you, its tab gets a dot"
Env ZOOM "tabs"
Sleep 2s
Env CUE "agent c-live-e state=blocked kind=permission 'msg=permission prompt' 'line=' 'line=────────────────────────────────────────────────────────────────────────────────' 'line= Bash command' 'line=' 'line=   mkdocs build --strict' 'line=   Build the docs site' 'line=' 'line= Do you want to proceed?' 'line= ❯ 1. Yes' 'line=   2. No'"
Ctrl+]
Sleep 3.5s
Env CAPTION "A dot: the agent waits for your answer or permission"
Env ZOOM "tabs"
Sleep 3.5s
Env CAPTION "To go there: Ctrl t, the right arrow to that tab, then Enter"
Env ZOOM "tabs"
Sleep 2s
Ctrl+t
Sleep 1s
Right
Sleep 1s
Right
Sleep 1s
Right
Sleep 1.5s
Enter
Wait+Screen /mkdocs build --strict/
Sleep 3s
Env CAPTION "A click on the tab works too"
Sleep 3s

Source demo/common/stop.tape

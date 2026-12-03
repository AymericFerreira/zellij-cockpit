# Title: Attention on every tab
# About: See which agent needs you, without opening every tab
Source demo/common/settings.tape
Source demo/common/start.tape

Env CAPTION "The top bar lists your tabs"
Sleep 3s
Env CAPTION "Each tab shows the state of its agents"
Sleep 3.5s
Env CAPTION "driftnote-cli is working. When it finishes, its tab gets a check mark"
Sleep 2s
Env CUE "agent c-live-d state=done 'msg=12 tests pass' 'line=● Bash(cargo test)' 'line=  ⎿  12 passed'"
Ctrl+]
Sleep 3s
Env CAPTION "When an agent waits for you, its tab gets a dot"
Sleep 2s
Env CUE "agent c-live-e state=blocked kind=permission 'msg=permission prompt' 'line=' 'line=────────────────────────────────────────' 'line= Bash command' 'line=' 'line=   mkdocs build --strict' 'line=   Build the docs site' 'line=' 'line= Do you want to proceed?' 'line= ❯ 1. Yes' 'line=   2. No'"
Ctrl+]
Sleep 3s
Env CAPTION "Click the tab to go to that agent"
Sleep 1.5s
Env KEY "Click"
Env CUE "click ashgrove-docs"
Ctrl+]
Wait+Screen /mkdocs build --strict/
Sleep 3.5s

Source demo/common/stop.tape

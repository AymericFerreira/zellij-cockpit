# Click a tab on the bar to go to it. vhs has no mouse: each Ctrl+] makes
# tmux send zellij a click on the next tab given to --click.
Source demo/common/settings.tape

Hide
Type "just demo-start && python3 tests/e2e/run.py demo attach --click mossgate-web --click driftnote-cli; just demo-stop"
Enter
Wait+Screen /done, not seen yet/
Sleep 1s
Show

Sleep 2s
Ctrl+]
Wait+Screen /(?m)^> Add a dark mode/
Sleep 2.5s
Ctrl+]
Wait+Screen /(?m)^> Let every config key/
Sleep 2.5s

Source demo/common/stop.tape

# cockpit-tree --json prints the tree as JSON, for scripts and assistants.
Source demo/common/settings.tape
Source demo/common/start-shell.tape

Sleep 1s
Type "cockpit-tree --json | jq -c '.repos[]'"
Sleep 500ms
Enter
Wait+Screen /ashgrove-docs.*idle/
Sleep 3s
Type@40ms `cockpit-tree --json --questions | jq '.panes[] | select(.state == "needs_you") | {tab, title, question}'`
Sleep 500ms
Enter
Wait+Screen /"selected": 1/
Sleep 4s

Source demo/common/stop-shell.tape

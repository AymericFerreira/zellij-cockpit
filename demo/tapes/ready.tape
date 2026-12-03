# Title: Open the PR ready to merge
# About: One key takes you to the PR that waits for your merge
Source demo/common/settings.tape
Source demo/common/start.tape

Env CAPTION "PR #57, in another tab, is approved and ready to merge"
Sleep 3.5s
Env CAPTION "Alt r opens it in your browser, from anywhere"
Sleep 1.5s
Alt+r
Sleep 1.5s
Env BROWSER "https://github.com/fernlight-labs/driftnote-cli/pull/57"
Sleep 4.5s
Env CAPTION "Now PR #482 is ready too"
Env ZOOM "left-frame"
Sleep 1s
Env CUE "pr 482 ci=SUCCESS review=APPROVED"
Ctrl+]
Wait+Screen /#482 CI✓ ✓ready/
Sleep 3s
Env CAPTION "With several, Alt r shows only the ready PRs. o opens one"
Sleep 1.5s
Alt+r
Wait+Screen /PR #482 CI✓ ✓ready/
Env ZOOM "tree"
Sleep 4s
Type "o"
Sleep 1s
Env BROWSER "https://github.com/fernlight-labs/copperfox-api/pull/482"
Sleep 4.5s
Env CAPTION "In the tree, O opens a ready PR, without moving to it"
Sleep 1s
Alt+t
Wait+Screen /agents · /
Sleep 1.5s
Env ZOOM "tree"
Type "O"
Wait+Screen /1 of 2 ready/
Env BROWSER "https://github.com/fernlight-labs/copperfox-api/pull/482"
Sleep 4s
Env CAPTION "Press O again for the next one"
Env ZOOM "tree"
Sleep 1s
Type "O"
Wait+Screen /2 of 2 ready/
Env BROWSER "https://github.com/fernlight-labs/driftnote-cli/pull/57"
Sleep 4.5s

Source demo/common/stop.tape

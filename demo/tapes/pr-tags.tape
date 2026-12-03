# Title: PR tags on pane names
# About: The PR an agent opened, with its CI, review and comments, in the pane's frame
Source demo/common/settings.tape
Source demo/common/start.tape

Env CAPTION "This agent opened PR #482. Its pane name shows it"
Env ZOOM "left-frame"
Sleep 4s
Env CAPTION "CI passed, and two review comments wait for you"
Env ZOOM "left-frame"
Sleep 3.5s
Env CAPTION "After a new push, CI runs again"
Env ZOOM "left-frame"
Sleep 1s
Env CUE "pr 482 ci=PENDING threads=2"
Ctrl+]
Wait+Screen /#482 CI… /
Sleep 3s
Env CAPTION "CI passes, the threads are resolved, and a reviewer approves"
Env ZOOM "left-frame"
Sleep 1s
Env CUE "pr 482 ci=SUCCESS review=APPROVED threads=0"
Ctrl+]
Wait+Screen /#482 CI✓ ✓ready/
Sleep 3.5s
Env CAPTION "Once the PR is merged, the pane gets its name back"
Env ZOOM "left-frame"
Sleep 1s
Env CUE "pr 482 state=MERGED ci=SUCCESS review=APPROVED"
Ctrl+]
Wait+Screen /┌ Retry uploads with backoff/
Sleep 3.5s

Source demo/common/stop.tape

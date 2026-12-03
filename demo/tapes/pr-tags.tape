# Title: PR tags on pane names
# About: The PR an agent opened, from its first CI run to the merge, in the pane's frame
Source demo/common/settings.tape

# Start like common/start.tape, and let CI fail on PR #482 before the clip
# starts.
Hide
Type "just demo"
Enter
Wait+Screen /┌ #482 CI✓/
Env CUE "pr 482 ci=FAILURE"
Ctrl+]
Wait+Screen /┌ #482 CI✗ ·/
Sleep 1s
Show

Env CAPTION "This agent opened PR #482. Its pane name shows it"
Env ZOOM "left-frame"
Sleep 4s
Env CAPTION "CI failed on the PR"
Env ZOOM "left-frame"
Sleep 3s
Env CAPTION "The agent pushes a fix, and CI runs again"
Env ZOOM "left-frame"
Sleep 1s
Env CUE "pr 482 ci=PENDING"
Ctrl+]
Wait+Screen /#482 CI… ·/
Sleep 2.5s
Env CAPTION "CI passes"
Env ZOOM "left-frame"
Sleep 1s
Env CUE "pr 482 ci=SUCCESS"
Ctrl+]
Wait+Screen /#482 CI✓ ·/
Sleep 2.5s
Env CAPTION "Two review comments wait for an answer"
Env ZOOM "left-frame"
Sleep 1s
Env CUE "pr 482 ci=SUCCESS threads=2"
Ctrl+]
Wait+Screen /#482 CI✓ \S+2 ·/
Sleep 3s
Env CAPTION "Approved, and nothing blocks the merge: ready"
Env ZOOM "left-frame"
Sleep 1s
Env CUE "pr 482 ci=SUCCESS review=APPROVED"
Ctrl+]
Wait+Screen /#482 CI✓ ✓ready ·/
Sleep 3s
Env CAPTION "Once the PR is merged, the pane gets its own name back"
Env ZOOM "left-frame"
Sleep 1s
Env CUE "pr 482 state=MERGED ci=SUCCESS review=APPROVED"
Ctrl+]
Wait+Screen /┌ Retry uploads with backoff/
Sleep 3s

Source demo/common/stop.tape

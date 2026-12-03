# cockpit-setup --dry-run lists what setup would change, then shows each
# change as a diff. It writes nothing. The full output is long, so the clip
# shows the list, then the diff of the zellij config.
Source demo/common/settings.tape
Source demo/common/start-shell.tape

Sleep 1s
Type "cockpit-setup --dry-run | head -n 12"
Sleep 500ms
Enter
Wait+Screen /link ~\/.local\/bin\/cockpit-restart/
Sleep 4s
Type "clear"
Enter
Type@40ms "cockpit-setup --dry-run | grep -A 28 -e '--- ~/.config/zellij/config.kdl'"
Sleep 500ms
Enter
Wait+Screen /height "90%"/
Sleep 4s

Source demo/common/stop-shell.tape

# Title: Set up in one command
# About: cockpit-setup shows each change to your zellij and Claude Code config, and asks first
Source demo/common/settings.tape

# The shell of a new user, who installed the binaries but ran no setup.
Hide
Type "just demo-start && just demo-shell --fresh; just demo-stop"
Enter
Wait+Screen /demo@cockpit/
Type "clear"
Enter
Sleep 500ms
Show

Env CAPTION "--dry-run lists what setup would change, and writes nothing"
Sleep 1.5s
Type "cockpit-setup --dry-run | head -n 12"
Sleep 500ms
Enter
Wait+Screen /link ~\/.local\/bin\/cockpit-restart/
Env ZOOM "shell"
Sleep 4.5s
Env CAPTION "Each change shows as a diff, here your zellij config"
Type "clear"
Enter
Type@60ms "cockpit-setup --dry-run | grep -A 28 -e '--- ~/.config/zellij/config.kdl'"
Sleep 500ms
Enter
Wait+Screen /height "90%"/
Env ZOOM "shell"
Sleep 4.5s
Env CAPTION "Without --dry-run, it asks once, and backs up each file first"
Sleep 3.5s

Source demo/common/stop-shell.tape

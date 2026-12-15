plugins_dir := env_var('HOME') / ".config/zellij/plugins"
themes_dir := env_var('HOME') / ".config/zellij/themes"

[group("build")]
build-all:
    just build-helper
    just build-plugin

[group("build")]
build-helper:
    cargo build --release --bin cockpit-helper --bin cockpit-pr --bin cockpit-tree --bin cockpit-restart --bin cockpit-setup --features native

[group("build")]
build-plugin:
    cargo build --target wasm32-wasip1 --release --bin zellij-cockpit --features plugin

# Build, then pack the files a GitHub release carries into dist/.
# The release workflow runs this. Run it yourself to see the same files.
[group("build")]
dist: build-all
    #!/usr/bin/env bash
    set -euo pipefail
    host="$(rustc -vV | sed -n 's/^host: //p')"
    rm -rf dist
    # The tarball mirrors ~/.config/zellij, so one `tar -x` there installs it.
    mkdir -p dist/stage/plugins dist/stage/themes
    cp target/wasm32-wasip1/release/zellij-cockpit.wasm \
        target/release/cockpit-helper target/release/cockpit-pr \
        target/release/cockpit-tree target/release/cockpit-restart \
        target/release/cockpit-setup \
        dist/stage/plugins/
    cp assets/themes/cockpit.kdl dist/stage/themes/
    tar -czf "dist/zellij-cockpit-$host.tar.gz" --owner=0 --group=0 --numeric-owner \
        -C dist/stage plugins themes
    rm -rf dist/stage
    # The plugin also ships on its own: it runs on any platform zellij runs on.
    cp target/wasm32-wasip1/release/zellij-cockpit.wasm dist/
    cd dist
    sha256sum zellij-cockpit.wasm "zellij-cockpit-$host.tar.gz" > SHA256SUMS
    ls -l

[group("test")]
test:
    cargo test --features native

# Run the end-to-end tests in a throwaway zellij, cut off from your sessions.
# `just e2e filter_panes --keep` runs one scenario and keeps its folder if it fails.
[group("test")]
e2e *args:
    python3 tests/e2e/run.py {{args}}

# Start the demo session with fake repos and agents; detaching (Ctrl+b then d) stops it.
[group("demo")]
demo:
    python3 tests/e2e/run.py demo start
    -python3 tests/e2e/run.py demo attach
    python3 tests/e2e/run.py demo stop

# Start a fresh demo session in the background, in its fixed first state.
[group("demo")]
demo-start:
    python3 tests/e2e/run.py demo start

# Attach this terminal to the demo session. Ctrl+b then d detaches.
[group("demo")]
demo-attach:
    python3 tests/e2e/run.py demo attach

# Stop the demo session and remove its folder.
[group("demo")]
demo-stop:
    python3 tests/e2e/run.py demo stop

# A bash in the demo world, with a made-up prompt and a new user's HOME.
[group("demo")]
demo-shell *args:
    python3 tests/e2e/run.py demo shell {{args}}

# Start a demo, fail if a real user, host or path shows on any tab, then stop it.
[group("demo")]
demo-check:
    python3 tests/e2e/run.py demo check

# Record every clip of demo/clips.txt with vhs, then join them into one video.
# Each clip also gives a GIF. Everything goes to demo/out/.
[group("demo")]
video:
    python3 demo/record.py

# Record only these clips, and their GIFs, without the video: `just clip filter`.
[group("demo")]
clip +names:
    python3 demo/record.py {{names}}

# Build, then copy the wasm plugin and native helper into the zellij plugins dir.
[group("install")]
install: build-all
    mkdir -p "{{plugins_dir}}"
    @# Copy, then rename over the old file: a running cockpit-pr watcher makes a
    @# plain cp fail with "Text file busy", and the rename keeps it running.
    for f in target/wasm32-wasip1/release/zellij-cockpit.wasm target/release/cockpit-helper target/release/cockpit-pr target/release/cockpit-tree target/release/cockpit-restart target/release/cockpit-setup; do \
        cp "$f" "{{plugins_dir}}/.$(basename "$f").new" && mv -f "{{plugins_dir}}/.$(basename "$f").new" "{{plugins_dir}}/$(basename "$f")" || exit 1; \
    done
    @# zellij 0.46 tracks commands itself. Removing the old shell script turns a
    @# leftover `[ -f ... ] && . .../cockpit-shell.sh` line in a shell rc into a no-op.
    rm -f "{{plugins_dir}}/cockpit-shell.sh"
    @# The theme does nothing until `theme "cockpit"` is in the zellij config.
    mkdir -p "{{themes_dir}}"
    cp assets/themes/cockpit.kdl "{{themes_dir}}/cockpit.kdl"
    @echo ""
    @echo "Installed plugin, helper, cockpit-pr, cockpit-tree, cockpit-restart and cockpit-setup to {{plugins_dir}}"
    @echo "Installed the cockpit theme to {{themes_dir}}"
    @echo "Next: run 'just setup'. It shows each change to your zellij and Claude Code config, and asks first."

# Set up the zellij config and the Claude Code hooks: shows a diff, asks once, backs up.
# `just setup --dry-run` only shows the changes; `just setup --yes` does not ask.
[group("install")]
setup *args:
    "{{plugins_dir}}/cockpit-setup" {{args}}

# After a reboot, `cockpit-restart --go --before-boot` reopens the tabs. Linux only.
# Save a record of a zellij session every 5 minutes, with a systemd user timer.
[group("install")]
autosave session="cockpit":
    #!/usr/bin/env bash
    set -euo pipefail
    command -v systemctl >/dev/null || { echo "autosave needs systemd, so Linux."; exit 1; }
    session={{quote(session)}}
    # The unit gets the name back with %I. A "-" would come back as a "/", and
    # systemd refuses a space, so every instance name must go through this.
    unit="cockpit-autosave@$(systemd-escape -- "$session")"
    [ -x "{{plugins_dir}}/cockpit-restart" ] || { echo "Run 'just install' first."; exit 1; }
    units="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
    mkdir -p "$units"
    # A timer runs without the variables of your shell. Write in the ones
    # cockpit-restart needs, to find zellij, its session and the records.
    # Run `just autosave` again after one of them changes.
    environment=""
    for name in PATH XDG_STATE_HOME ZELLIJ_SOCKET_DIR; do
        value=${!name-}
        [ -n "$value" ] || continue
        # systemd reads \, " and % in a quoted value.
        value=${value//\\/\\\\}
        value=${value//\"/\\\"}
        value=${value//%/%%}
        environment+="Environment=\"$name=$value\""$'\n'
    done
    service=$(<assets/systemd/cockpit-autosave@.service)
    printf '%s\n' "${service/@ENVIRONMENT@/"${environment%$'\n'}"}" > "$units/cockpit-autosave@.service"
    cp assets/systemd/cockpit-autosave@.timer "$units/"
    systemctl --user daemon-reload
    systemctl --user enable --now "$unit.timer"
    # Save once now, and show what it said. The journal lines after this
    # cursor are the ones of this run. Without a cursor, the ones from now.
    cursor=$(journalctl --user -n 0 --show-cursor -q 2>/dev/null | sed -n 's/^-- cursor: //p' || true)
    after=(--since "@$(date +%s.%6N)")
    [ -z "$cursor" ] || after=(--after-cursor "$cursor")
    code=0
    systemctl --user start "$unit.service" || code=$?
    if [ "$code" -ne 0 ]; then
        # Every line of this run: when the program did not start, only
        # systemd says why, and the last line of the program is an old one.
        journalctl --user -u "$unit.service" "${after[@]}" -o cat --no-pager || true
        echo "The timer is on for '$session', but the first save failed." >&2
        exit "$code"
    fi
    journalctl --user -u "$unit.service" _COMM=cockpit-restart -n 1 -o cat --no-pager || true
    echo ""
    echo "Autosave is on for '$session'. Next run:"
    systemctl --user list-timers "$unit.timer" --no-pager | sed -n 2p

# Stop every autosave timer and remove the unit files. The records stay.
# When systemctl fails, it warns and goes on, so `just uninstall` removes the rest.
[private]
autosave-uninstall:
    #!/usr/bin/env bash
    set -euo pipefail
    units="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
    [ -e "$units/cockpit-autosave@.timer" ] || exit 0
    for timer in "$units"/timers.target.wants/cockpit-autosave@*.timer; do
        [ -L "$timer" ] || continue
        name=$(basename "$timer")
        systemctl --user disable --now "$name" || {
            echo "Warning: systemctl could not stop $name. It can run until you reboot." >&2
            rm -f "$timer"
        }
    done
    rm -f "$units/cockpit-autosave@.service" "$units/cockpit-autosave@.timer"
    systemctl --user daemon-reload ||
        echo "Warning: systemd did not reload. It can show the old units until you reboot." >&2

# Stop saving records of a zellij session. The records stay.
[group("install")]
autosave-off session="cockpit":
    #!/usr/bin/env bash
    set -euo pipefail
    instance=$(systemd-escape -- {{quote(session)}})
    systemctl --user disable --now "cockpit-autosave@$instance.timer"

[group("install")]
uninstall: autosave-uninstall
    rm -f "{{themes_dir}}/cockpit.kdl"
    rm -f "{{plugins_dir}}/zellij-cockpit.wasm" "{{plugins_dir}}/cockpit-helper" "{{plugins_dir}}/cockpit-shell.sh" "{{plugins_dir}}/cockpit-pr" "{{plugins_dir}}/cockpit-tree" "{{plugins_dir}}/cockpit-restart" "{{plugins_dir}}/cockpit-setup"

# Rebuild + install, then hot-reload the bar in the running zellij session (no restart).
#
# `config` MUST match the plugin block in your layout, e.g. `just reload preset=full,interval=2`.
# Zellij keys a plugin instance by url *and* configuration: with a mismatched config it does not
# recognize the running bar, and opens the plugin in a new pane instead of reloading it.
#
# The helper needs no reload - the plugin re-spawns it every tick, so `just install` alone is
# enough for helper-only changes to appear on the next refresh.
[group("run")]
reload config="": install
    zellij action start-or-reload-plugin {{ if config == "" { "" } else { "-c " + config } }} "file:{{plugins_dir}}/zellij-cockpit.wasm"
    @echo ""
    @echo "Reloaded the bar in this session."

# Print the metrics line the plugin consumes (for debugging the helper).
[group("run")]
helper:
    cargo run --release --bin cockpit-helper --features native

# Check local install/config prerequisites without starting zellij.
[group("run")]
doctor:
    cargo run --release --bin cockpit-helper --features native -- doctor

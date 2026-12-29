#!/usr/bin/env bash
# Run the real installer with only the commands below in its PATH.
set -euo pipefail
source_dir=$(cd "$(dirname "$0")/.." && pwd)
# This shell test does not build or start the service. Require a review of
# the idle fixture and installer allowlist when its advertised version changes.
if ! grep -Eq '^[[:space:]]*library_version: ipc::CLIP_VERSION,' "$source_dir/crates/cli/src/service.rs" ||
   ! grep -q '^pub const CLIP_VERSION: u8 = 2;' "$source_dir/crates/core/src/ipc.rs"; then
    echo "Check the service library version against the installer and its fixtures." >&2
    exit 1
fi
tree=$(mktemp -d)
trap 'rm -rf -- "$tree"' EXIT
mkdir -p "$tree/bin" "$tree/src/target/release" "$tree/run" "$tree/home/.local/bin"
cp "$source_dir/install.sh" "$tree/src/"
for cmd in bash dirname timeout jq; do
    ln -s "$(command -v "$cmd")" "$tree/bin/$cmd"
done

cat > "$tree/bin/mock" <<'MOCK'
#!/bin/bash
set -eu
cmd=${0##*/}
echo "$cmd $*" >> "$HOME/log"
case $cmd in
    cargo) [[ $* == "build --release" ]] ;;
    install)
        if [[ $* == *xdm100d* ]]; then echo new > "$HOME/.local/bin/xdm100d"; fi ;;
    cmp) exit 0 ;;
    sudo) exit 1 ;;
    systemctl)
        case $2 in
            show)
                case $(<"$HOME/phase") in
                    fresh|stale|probe-*|late-probe-*) printf 'ActiveState=inactive\nMainPID=0\n' ;;
                    unavailable) exit 1 ;;
                    starting) printf 'ActiveState=activating\nMainPID=42\n' ;;
                    no-pid) echo ActiveState=active ;;
                    replaced) printf 'MainPID=43\nActiveState=active\n' ;;
                    *) printf 'MainPID=42\nActiveState=active\n' ;;
                esac ;;
            enable)
                case $scenario in
                    late-call) echo call > "$HOME/phase" ;;
                    late-pending|late-blind|late-legacy|late-probe-*) echo "${scenario#late-}" > "$HOME/phase" ;;
                    late-unknown) echo missing > "$HOME/phase" ;;
                    late-missing-helper) echo probe-missing > "$HOME/phase" ;;
                    late-lock) echo locked > "$HOME/phase" ;;
                    late-save) echo device-saving > "$HOME/phase" ;;
                    interrupted) kill -TERM "$PPID" ;;
                esac ;;
            daemon-reload|restart) ;;
            *) exit 1 ;;
        esac ;;
    lslocks)
        [[ $1 == --pid && $2 == 42 ]] || exit 1
        case $(<"$HOME/phase") in
            locked) printf 'POSIX READ\nFLOCK WRITE\n' ;;
            device|late-save)
                # The old two-column query cannot distinguish the microphone from a take.
                if [[ $* == *TYPE,MODE,PATH* ]]; then
                    printf 'FLOCK WRITE /dev/hidraw13\n'
                else
                    printf 'FLOCK WRITE\n'
                fi ;;
            device-saving) printf 'FLOCK WRITE /dev/hidraw13\nFLOCK WRITE /recordings/take\n' ;;
            saving-device) printf 'FLOCK WRITE /recordings/take\nFLOCK WRITE /dev/hidraw0\n' ;;
            similar) printf 'FLOCK WRITE /dev/hidraw13/other\n' ;;
            missing-path) printf 'FLOCK WRITE /dev/hidraw3\nFLOCK WRITE\n' ;;
            lock-error) exit 1 ;;
        esac ;;
    xdm100d)
        [[ $* == install-socket ]] || exit 1
        case $(<"$HOME/phase") in
            fresh) echo absent ;;
            stale|late-probe-*) echo refused ;;
            probe-listening) echo listening ;;
            probe-denied) echo "Permission denied" >&2; exit 1 ;;
            probe-timeout) exit 124 ;;
            probe-invalid) echo unexpected ;;
            probe-error) echo refused; exit 1 ;;
            *) exit 1 ;;
        esac ;;
    socat)
        [[ $PWD == "$XDG_RUNTIME_DIR" && $* == "-t1 - UNIX-CONNECT:xdm100.sock,shut-none" ]] || exit 1
        read -r first && read -r second
        [[ $first == '"get"' && $second == '"list_calls"' ]] || exit 1
        state='{"state":{"library_version":2,"call_activity":"idle","recorder":{"recording":false,"dir":null,"playing_clip":false}}}'
        call='{"call":null}'
        case $(<"$HOME/phase") in
            recording) state=$(jq -c '.state.recorder.recording = true' <<< "$state") ;;
            saving) state=$(jq -c '.state.recorder.dir = "take"' <<< "$state") ;;
            call) call='{"call":{"app":"Example","notes":false}}' ;;
            notes) call='{"call":{"app":"Example","notes":true}}' ;;
            changed) echo '{"call":{"app":"Example","notes":true}}' ;;
            pending) state=${state/idle/pending} ;;
            active) state=${state/idle/active} ;;
            blind) state=${state/idle/unavailable} ;;
            unknown-activity) state=${state/idle/unrecognised} ;;
            mid-probe) echo "${state/idle/pending}" ;;
            v1-idle) state='{"state":{"library_version":1,"call_activity":"idle","recorder":{"recording":false,"dir":null}}}' ;;
            legacy) state='{"state":{"library_version":1,"listener_status":"ready","recorder":{"recording":false,"dir":null}}}' ;;
            missing-activity) state=$(jq -c 'del(.state.call_activity)' <<< "$state") ;;
            wrong-activity) state=$(jq -c '.state.call_activity = false' <<< "$state") ;;
            new-pid) echo replaced > "$HOME/phase" ;;
            old) state=$(jq -c 'del(.state.library_version)' <<< "$state") ;;
            zero) state=$(jq -c '.state.library_version = 0' <<< "$state") ;;
            future) state=$(jq -c '.state.library_version = 3' <<< "$state") ;;
            wrong-version) state=$(jq -c '.state.library_version = "2"' <<< "$state") ;;
            no-state) echo "$call"; exit 0 ;;
            missing) echo "$state"; exit 0 ;;
            no-service) exit 1 ;;
            no-dir) state=$(jq -c 'del(.state.recorder.dir)' <<< "$state") ;;
            wrong-type) state=$(jq -c '.state.recorder.recording = "false"' <<< "$state") ;;
            wrong-call) call='{"call":false}' ;;
            error) call='{"call_history_error":"unavailable"}' ;;
            malformed) echo 'invalid private text' ;;
            partial) echo "$state"; printf '%s' "$call"; exit 0 ;;
            timeout) echo "$state"; echo "$call"; exit 124 ;;
        esac
        echo "$state"
        echo "$call"
        echo '{"past_calls":[]}' ;;
    *) exit 1 ;;
esac
MOCK
chmod +x "$tree/bin/mock"
ln -s "$tree/bin/mock" "$tree/src/target/release/xdm100d"
for cmd in cargo install cmp sudo systemctl socat lslocks; do
    ln -s mock "$tree/bin/$cmd"
done

count=0
check() {
    local name=$1 expected=$2 installed=${3:-old} status=0 home="$tree/home"
    echo old > "$home/.local/bin/xdm100d"
    echo "$name" > "$home/phase"
    : > "$home/log"
    { env -i HOME="$home" PATH="$tree/bin" XDG_RUNTIME_DIR="$tree/run" scenario="$name" \
        bash "$tree/src/install.sh" "${@:4}" || status=$?; } > "$tree/out" 2>&1
    if [[ $expected == idle ]]; then
        [[ $status == 0 && $(grep -c '^systemctl --user restart xdm100.service$' "$home/log") == 1 ]] || return 1
    else
        [[ $status != 0 ]] && ! grep -q ' restart ' "$home/log" || return 1
    fi
    if [[ $installed == old ]]; then
        ! grep -Eq '^(install |sudo |systemctl --user (daemon-reload|enable))' "$home/log" || return 1
    elif [[ $name == late-* ]]; then
        grep -q 'new files are installed' "$tree/out" || return 1
    fi
    [[ $(<"$home/.local/bin/xdm100d") == "$installed" ]] || return 1
    [[ $expected == interrupted ]] || grep -iq "$expected" "$tree/out" || return 1
    ! grep -Eq 'private text|notes off' "$tree/out" || return 1
    count=$((count+1))
}
test_case() {
    check "$@" || { echo "FAILED $1"; cat "$tree/home/log" "$tree/out"; exit 1; }
}
test_case idle idle new
test_case device idle new
for name in device-saving saving-device similar missing-path; do test_case "$name" busy; done
test_case late-save busy new
test_case v1-idle idle new
for name in recording saving locked call notes changed pending active mid-probe; do test_case "$name" busy; done
for name in unavailable starting no-pid new-pid no-service old zero future wrong-version missing no-state no-dir \
            missing-activity wrong-activity \
            wrong-type wrong-call error malformed partial timeout lock-error blind legacy unknown-activity; do
    test_case "$name" unknown
done
test_case late-call busy new
test_case late-pending busy new
test_case late-blind unknown new
test_case late-legacy unknown new
test_case late-lock busy new
test_case late-unknown unknown new
test_case interrupted interrupted new
test_case fresh idle new
touch "$tree/run/xdm100.sock"
test_case stale unknown
test_case stale idle new --confirm-stopped
for failure in denied timeout invalid error listening; do
    test_case "probe-$failure" unknown old --confirm-stopped
    test_case "late-probe-$failure" unknown new --confirm-stopped
done
test_case legacy unknown old --confirm-stopped
test_case pending busy old --confirm-stopped
test_case notes busy old --confirm-stopped
test_case unavailable unknown old --confirm-stopped
unlink "$tree/src/target/release/xdm100d"
test_case probe-missing unknown old --confirm-stopped
test_case late-missing-helper unknown new --confirm-stopped
echo "$count installer cases passed"

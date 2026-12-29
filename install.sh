#!/usr/bin/env bash
# Build the release programs and install them for this user. The udev rule needs sudo and is copied
# only when it is missing or different.
set -euo pipefail
cd "$(dirname "$0")"

confirm_stopped=false
if [[ $# == 1 && $1 == --confirm-stopped ]]; then
    confirm_stopped=true
elif [[ $# != 0 ]]; then
    echo "Usage: ./install.sh [--confirm-stopped]" >&2
    exit 2
fi

if [ -z "${CARGO_TARGET_DIR:-}" ] && [ -L target ]; then
    export CARGO_TARGET_DIR="$(readlink -f target)"
fi
target_dir="${CARGO_TARGET_DIR:-target}"

daemon_activity() {
    # "status" defaults missing fields and "calls" prints prose. Ask for both
    # raw IPC events instead. EOF would make the service drop the peer before
    # replying, so keep the socket open for one second after the requests.
    printf '"get"\n"list_calls"\n' |
        timeout 3s socat -t1 - UNIX-CONNECT:xdm100.sock,shut-none |
        jq -Rser '
            def supported:
                type == "object" and length == 1 and
                (if has("state") then
                    (.state.library_version == 1 or .state.library_version == 2) and
                    (.state.recorder | (.recording | type == "boolean") and
                        has("dir") and (.dir == null or (.dir | type == "string")))
                 elif has("call") then .call == null or (.call.notes | type == "boolean")
                 else (.past_calls | type == "array") end);
            # A partial last line can mean the probe ended mid-reply.
            if endswith("\n") then split("\n")[:-1] | map(fromjson) else [] end |
            if any(.[]; supported | not) then "unknown"
            elif any(.[]; .state.recorder.recording or .state.recorder.dir != null or .call != null or
                     .state.call_activity == "pending" or .state.call_activity == "active") then "busy"
            # call:null also covers the first three seconds and a lost watcher.
            elif any(.[]; has("state") and .state.call_activity != "idle") then "unknown"
            elif any(.[]; has("state")) and any(.[]; has("call")) then "idle"
            else "unknown" end'
}

service_state() {
    timeout 3s systemctl --user show --property=ActiveState,MainPID xdm100.service
}

activity() {
    local runtime=${XDG_RUNTIME_DIR:-${TMPDIR:-/tmp}}
    local unit key value state= pid= result locks current socket kind mode path
    unit=$(service_state) || return 1
    while IFS='=' read -r key value; do
        case $key in
            ActiveState) state=$value ;;
            MainPID) pid=$value ;;
        esac
    done <<< "$unit"
    if [[ $state == inactive && $pid == 0 ]]; then
        # Use the new build even when the installed service predates this check.
        socket=$(timeout 3s "$target_dir/release/xdm100d" install-socket) || return 1
        [[ $socket == absent || ( $socket == refused && $confirm_stopped == true ) ]] || return 1
        echo idle
        return
    fi
    [[ $state == active && $pid =~ ^[1-9][0-9]*$ ]] || return 1
    cd -- "$runtime" || return 1
    result=$(daemon_activity) || return 1
    if [[ $result == idle ]]; then
        # lock_recording keeps an exclusive flock through finalisation, even
        # between parts of a long take. Do not compete for the recorder's lock.
        # Device::open also holds a write flock while the microphone is connected.
        # Exclude only that device path. An unidentified lock still blocks the update.
        locks=$(timeout 3s lslocks --pid "$pid" --raw --noheadings --notruncate --output TYPE,MODE,PATH) || return 1
        while read -r kind mode path; do
            if [[ $kind == FLOCK && $mode == WRITE* && ! $path =~ ^/dev/hidraw[0-9]+$ ]]; then
                result=busy
                break
            fi
        done <<< "$locks"
        current=$(service_state) || return 1
        [[ $current == "$unit" ]] || return 1
    fi
    echo "$result"
}

require_idle() {
    local result
    result=$(activity 2>/dev/null) || result=unknown
    case $result in
        idle) echo "XDM-100 is idle."; return ;;
        busy) echo "XDM-100 is busy. Wait for calls to end, stop any manual recording and let everything finish saving." >&2 ;;
        *) echo "XDM-100 activity is unknown. Check the service, jq, socat and lslocks." >&2 ;;
    esac
    echo "$1 The service was not restarted. Run ./install.sh again when idle." >&2
    exit 1
}

cargo build --release
require_idle "Installed files are unchanged."
install -Dm755 -t "$HOME/.local/bin" "$target_dir/release/"{xdm100d,xdm100-gui,xdm100-words}
install -Dm644 -t "$HOME/.local/share/applications" desktop/xdm100.desktop
install -Dm644 -t "$HOME/.config/systemd/user" systemd/xdm100.service

rule=70-rode-xdm100.rules
if ! cmp -s "udev/$rule" "/etc/udev/rules.d/$rule"; then
    sudo install -m644 "udev/$rule" /etc/udev/rules.d/
    sudo udevadm control --reload
    sudo udevadm trigger --subsystem-match=hidraw
fi

systemctl --user daemon-reload
systemctl --user enable xdm100.service
require_idle "The new files are installed."
systemctl --user restart xdm100.service

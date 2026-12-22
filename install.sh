#!/usr/bin/env bash
# Build the release programs and install them for this user. The udev rule needs sudo and is copied
# only when it is missing or different.
set -euo pipefail
cd "$(dirname "$0")"

if [ -z "${CARGO_TARGET_DIR:-}" ] && [ -L target ]; then
    export CARGO_TARGET_DIR="$(readlink -f target)"
fi
target_dir="${CARGO_TARGET_DIR:-target}"

cargo build --release
install -Dm755 -t "$HOME/.local/bin" "$target_dir/release/xdm100d" "$target_dir/release/xdm100-gui"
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
systemctl --user restart xdm100.service

#!/usr/bin/env bash
# Pass the two test executables printed by
#   cargo test --locked --offline -p xdm100-audio --lib --no-run
#   cargo test --locked --offline -p xdm100d --bin xdm100d --no-run
set -euo pipefail
audio=${1:?expected the xdm100-audio test executable}
cli=${2:?expected the xdm100d test executable}

# Only the executables and system libraries are visible. Give the disk-full
# test its own 2 MiB filesystem. The long WAV is sparse even in the sandbox.
isolated() {
    local bin=$1
    shift
    bwrap --unshare-net --unshare-pid --die-with-parent --clearenv \
        --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib /lib64 \
        --proc /proc --dev /dev --size 33554432 --tmpfs /tmp --size 2097152 --tmpfs /small \
        --chdir /tmp --setenv HOME /tmp --setenv PATH /usr/bin:/bin --setenv XDM_SMALL_DISK /small \
        --ro-bind "$bin" /test /test --test-threads=1 "$@" |
        awk '{print} /test result: ok\. [1-9]/ {passed=1} END {exit !passed}'
}

isolated "$audio" recorder:: export::
isolated "$audio" --ignored --exact recorder::tests::a_full_disk_is_told --nocapture
isolated "$audio" --ignored --exact recorder::lab::full_disk_during_gap --nocapture
isolated "$audio" --ignored --exact recorder::lab::long_recording_pipeline --nocapture
isolated "$cli" calls::tests:: calls::hear::tests:: words::transcribe::tests::
# Give the process-wide finished-recording queue and analysis counter a single producer.
isolated "$cli" words::tests::

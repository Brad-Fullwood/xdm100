//! Checks made before a firmware update. They read system files only and send nothing to the mic.
use crate::{
    protocol::{APP_VID, BOOTLOADER_PID},
    transport::{Bus, DeviceInfo, HidrawBus},
};
use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const RULES: &str = include_str!("../../../udev/70-rode-xdm100.rules");
/// Fixed text that runs as root. The rule file arrives on standard input.
const INSTALL_SCRIPT: &str = "set -e; \
    install -Dm644 /dev/stdin /etc/udev/rules.d/70-rode-xdm100.rules; \
    udevadm control --reload; \
    udevadm trigger --subsystem-match=hidraw";
/// systemd's rule that acts on the uaccess tag. A tag added by a later file has no effect.
const UACCESS_FILE: &str = "73-seat-late.rules";
const MIN_BATTERY: u8 = 30;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Check {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

fn check(name: &str, ok: bool, detail: impl Into<String>) -> Check {
    Check {
        name: name.into(),
        ok,
        detail: detail.into(),
    }
}

pub fn preflight() -> Vec<Check> {
    let devices = HidrawBus.enumerate().unwrap_or_default();
    vec![
        microphone(&devices),
        permission(update_rule_installed()),
        power(&read_supplies(Path::new("/sys/class/power_supply"))),
        in_use(&programs_using(&devices)),
    ]
}

fn microphone(devices: &[DeviceInfo]) -> Check {
    let (ok, detail) = match devices {
        [] => (
            false,
            "No XDM-100 was found, so plug it straight into the computer and try again.",
        ),
        [one] if one.pid == BOOTLOADER_PID => (
            true,
            "The XDM-100 is connected and waiting in update mode, so the update can carry on.",
        ),
        [_] => (true, "The XDM-100 is connected."),
        _ => (
            false,
            "More than one XDM-100 is connected, so unplug all but the one you want to update.",
        ),
    };
    check("microphone", ok, detail)
}

fn permission(installed: bool) -> Check {
    check(
        "permission",
        installed,
        if installed {
            "This computer lets you update the microphone."
        } else {
            "This computer does not yet let you write to the microphone in update mode, so install \
             the permission file first."
        },
    )
}

#[derive(Debug, Default)]
struct Supply {
    kind: String,
    /// "Device" for the battery of a mouse or headset.
    scope: String,
    online: bool,
    capacity: Option<u8>,
}

fn read_supplies(dir: &Path) -> Vec<Supply> {
    let Ok(entries) = fs::read_dir(dir) else {
        return vec![];
    };
    entries
        .flatten()
        .map(|entry| {
            let read = |name| {
                fs::read_to_string(entry.path().join(name))
                    .unwrap_or_default()
                    .trim()
                    .to_owned()
            };
            Supply {
                kind: read("type"),
                scope: read("scope"),
                online: read("online").parse::<u8>().is_ok_and(|v| v > 0),
                capacity: read("capacity").parse().ok(),
            }
        })
        .collect()
}

fn power(supplies: &[Supply]) -> Check {
    let own = || supplies.iter().filter(|s| s.scope != "Device");
    let has_battery = own().any(|s| s.kind == "Battery");
    let plugged_in = own().any(|s| s.kind != "Battery" && s.online);
    let charge = own()
        .filter(|s| s.kind == "Battery")
        .filter_map(|s| s.capacity)
        .max();
    let (ok, detail) = match charge {
        _ if !has_battery || plugged_in => (true, "The computer is on mains power.".into()),
        Some(charge) if charge >= MIN_BATTERY => {
            (true, format!("The battery is at {charge}%, which is enough."))
        }
        Some(charge) => (
            false,
            format!("The battery is at {charge}%, so plug in the charger before updating."),
        ),
        None => (
            false,
            "The battery level could not be read, so plug in the charger before updating.".into(),
        ),
    };
    check("power", ok, detail)
}

/// Names of the programs that have one of the mic's nodes open. Other users' programs are not visible.
fn programs_using(devices: &[DeviceInfo]) -> Vec<String> {
    let mut names = vec![];
    for process in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(files) = fs::read_dir(process.path().join("fd")) else {
            continue;
        };
        if files
            .flatten()
            .filter_map(|f| fs::read_link(f.path()).ok())
            .any(|target| devices.iter().any(|d| d.node == target))
        {
            names.push(
                fs::read_to_string(process.path().join("comm"))
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
            );
        }
    }
    names
}

fn in_use(programs: &[String]) -> Check {
    // The update stops our own service itself.
    let mut others: Vec<&str> = programs
        .iter()
        .map(String::as_str)
        .filter(|name| *name != "xdm100d")
        .collect();
    others.sort_unstable();
    others.dedup();
    if others.is_empty() {
        check("in_use", true, "No other program is using the microphone.")
    } else {
        check(
            "in_use",
            false,
            format!(
                "Another program is using the microphone, so close {} and try again.",
                others.join(", ")
            ),
        )
    }
}

/// Whether udev lets the logged-in user open the mic in update mode.
pub fn update_rule_installed() -> bool {
    // In udev's order: a file in an earlier folder replaces one of the same name in a later folder.
    let mut files = BTreeMap::new();
    for dir in [
        "/etc/udev/rules.d",
        "/run/udev/rules.d",
        "/usr/local/lib/udev/rules.d",
        "/usr/lib/udev/rules.d",
    ] {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            files
                .entry(entry.file_name().to_string_lossy().into_owned())
                .or_insert(entry.path());
        }
    }
    files.iter().any(|(name, path)| {
        file_in_time(name)
            && fs::read_to_string(path).is_ok_and(|text| covers_update_mode(&text))
    })
}

fn file_in_time(name: &str) -> bool {
    name.ends_with(".rules") && name < UACCESS_FILE
}

/// Whether a rule file tags the hidraw node of 19f7:0034 with uaccess. A rule with a condition that is
/// not understood here does not count.
fn covers_update_mode(text: &str) -> bool {
    text.replace("\\\n", " ").lines().any(|line| {
        let line = line.trim();
        !line.starts_with('#') && rule_covers(line).unwrap_or(false)
    })
}

/// `None` for a line that does not parse.
fn rule_covers(mut line: &str) -> Option<bool> {
    let vendor = format!("{APP_VID:04x}");
    let product = format!("{BOOTLOADER_PID:04x}");
    let (mut names_vendor, mut tagged) = (false, false);
    loop {
        line = line.trim_start_matches([' ', '\t', ',']);
        if line.is_empty() {
            return Some(names_vendor && tagged);
        }
        let (left, rest) = line.split_once('"')?;
        let (value, rest) = rest.split_once('"')?;
        line = rest;
        let left = left.trim();
        let key = left.trim_end_matches(['=', '!', '+', '-', ':']);
        let op = &left[key.len()..];
        let key = key.trim();
        if key == "TAG" && matches!(op, "+=" | "=" | ":=") {
            tagged |= value == "uaccess";
            continue;
        }
        if !matches!(op, "==" | "!=") {
            continue;
        }
        let actual = match key {
            "SUBSYSTEM" | "SUBSYSTEMS" => "hidraw",
            "KERNEL" => "hidraw0",
            "ACTION" => "add",
            "ATTRS{idVendor}" => &vendor,
            "ATTRS{idProduct}" => &product,
            _ => return Some(false),
        };
        let matches = value.split('|').any(|pattern| glob(pattern, actual));
        if matches != (op == "==") {
            return Some(false);
        }
        names_vendor |= key == "ATTRS{idVendor}" && op == "==";
    }
}

/// `*` and `?` as in udev patterns.
fn glob(pattern: &str, text: &str) -> bool {
    match (pattern.chars().next(), text.chars().next()) {
        (None, None) => true,
        (Some('*'), _) => {
            glob(&pattern[1..], text) || (!text.is_empty() && glob(pattern, &text[1..]))
        }
        (Some('?'), Some(_)) => glob(&pattern[1..], &text[1..]),
        (Some(p), Some(t)) if p == t => glob(&pattern[p.len_utf8()..], &text[t.len_utf8()..]),
        _ => false,
    }
}

fn install_command() -> Command {
    let mut command = Command::new("pkexec");
    command.args(["/bin/sh", "-c", INSTALL_SCRIPT]);
    command
}

/// Install the udev rule file. The desktop asks for the password.
pub fn install_rules() -> Result<()> {
    let mut child = install_command()
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .context("The password prompt could not be opened because pkexec is not installed")?;
    // A cancelled prompt closes the pipe. The exit code says so below.
    let _ = child
        .stdin
        .take()
        .context("open the input of pkexec")?
        .write_all(RULES.as_bytes());
    match child.wait().context("wait for pkexec")?.code() {
        Some(0) => Ok(()),
        Some(126) => bail!("The password prompt was closed, so nothing was changed"),
        Some(127) => bail!("The password was not accepted, so nothing was changed"),
        _ => bail!("The permission file could not be installed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::APP_PID;
    use std::path::PathBuf;
    use xdm100_core::protocol::Firmware;

    const OLD: &str = r#"SUBSYSTEM=="hidraw", ATTRS{idVendor}=="19f7", ATTRS{idProduct}=="0033", TAG+="uaccess""#;

    #[test]
    fn reads_udev_rules() {
        assert!(covers_update_mode(RULES));
        assert!(!covers_update_mode(OLD));
        let new = OLD.replace("0033", "0034");
        assert!(covers_update_mode(&new));
        assert!(covers_update_mode(&OLD.replace("0033", "0033|0034")));
        assert!(covers_update_mode(&OLD.replace("0033", "003?")));
        assert!(covers_update_mode(&OLD.replace("0033", "*")));
        assert!(covers_update_mode(&new.replace(", TAG", ", \\\n  TAG")));
        assert!(covers_update_mode(
            r#"ACTION!="remove", KERNEL=="hidraw*", ATTRS{idVendor}=="19f7", MODE="0660", TAG+="uaccess""#
        ));
        assert!(!covers_update_mode(&format!("# {new}")));
        assert!(!covers_update_mode(&new.replace("TAG+=", "TAG-=")));
        assert!(!covers_update_mode(&new.replace("TAG+=", "TAG==")));
        assert!(!covers_update_mode(&new.replace("uaccess", "seat")));
        assert!(!covers_update_mode(&new.replace("19f7", "28de")));
        assert!(!covers_update_mode(&new.replace("\"hidraw\"", "\"usb\"")));
        assert!(!covers_update_mode(&format!(r#"ENV{{X}}=="1", {new}"#)));
        assert!(!covers_update_mode(r#"SUBSYSTEM=="hidraw", TAG+="uaccess"#));
    }

    #[test]
    fn the_rule_file_must_come_before_systemds_own() {
        assert!(file_in_time("70-rode-xdm100.rules"));
        assert!(!file_in_time("99-rode.rules"));
        assert!(!file_in_time("70-rode-xdm100.rules.bak"));
    }

    #[test]
    fn mains_power_or_enough_battery() {
        let supply = |kind: &str, online, capacity| Supply {
            kind: kind.into(),
            online,
            capacity,
            ..Supply::default()
        };
        let battery = |charge| supply("Battery", false, Some(charge));
        assert!(power(&[]).ok);
        assert!(power(&[battery(30)]).ok);
        assert!(!power(&[battery(29), supply("Mains", false, None)]).ok);
        assert!(power(&[battery(5), supply("Mains", true, None)]).ok);
        assert!(power(&[battery(5), supply("USB", true, None)]).ok);
        assert!(!power(&[supply("Battery", false, None)]).ok);
        let mouse = Supply {
            scope: "Device".into(),
            ..battery(90)
        };
        assert!(!power(&[battery(10), mouse]).ok);
    }

    #[test]
    fn exactly_one_microphone() {
        let mic = |pid| DeviceInfo {
            pid,
            serial: String::new(),
            firmware: Firmware(0x0100),
            report3_payload_len: 0,
            node: PathBuf::new(),
        };
        assert!(!microphone(&[]).ok);
        assert!(microphone(&[mic(APP_PID)]).ok);
        assert!(microphone(&[mic(BOOTLOADER_PID)]).ok);
        assert!(!microphone(&[mic(APP_PID), mic(BOOTLOADER_PID)]).ok);
    }

    #[test]
    fn only_our_own_service_may_use_the_microphone() {
        assert!(in_use(&["xdm100d".into()]).ok);
        let busy = in_use(&["steam".into(), "xdm100d".into(), "steam".into()]);
        assert!(!busy.ok);
        assert!(busy.detail.contains("close steam and"), "{}", busy.detail);
    }

    #[test]
    fn the_install_command_is_fixed() {
        let command = install_command();
        assert_eq!(command.get_program(), "pkexec");
        let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            args,
            [
                "/bin/sh",
                "-c",
                "set -e; install -Dm644 /dev/stdin /etc/udev/rules.d/70-rode-xdm100.rules; \
                 udevadm control --reload; udevadm trigger --subsystem-match=hidraw"
            ]
        );
    }
}

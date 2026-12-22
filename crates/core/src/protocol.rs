//! HID reports of the XDM-100. Builders and parsers only, no I/O.
//!
//! A command is an output report. The reply is the input report numbered one lower, and its first
//! byte repeats the first byte of the command. The second byte is `A` (accepted) or `N` (refused).

use serde::{Deserialize, Serialize};

pub const VENDOR: u16 = 0x19f7;
pub const PRODUCT: u16 = 0x0033;

const ACCEPTED: u8 = 0x41;

const DSP: u8 = 4;
const METER: u8 = 6;
const DEVICE: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum Effect {
    Compressor = 0,
    Gate = 1,
    Exciter = 2,
    BigBottom = 3,
}

impl Effect {
    pub const ALL: [Effect; 4] = [Self::Compressor, Self::Gate, Self::Exciter, Self::BigBottom];
}

/// Parameter 0 of every effect is its on/off switch.
pub const ENABLED: u8 = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum DeviceParam {
    HighPass = 1,
    Monitoring = 3,
    MonitorLevel = 4,
    Heartbeat = 6,
    Muted = 8,
    // 9 restores factory defaults, even on a read.
}

/// USB `bcdDevice`: 0x0110 is version 1.1.0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Firmware(pub u16);

impl Firmware {
    pub const CURRENT: Firmware = Firmware(0x0110);

    /// Firmware 1.0.0 stores gate values in a scale that is not fully understood.
    pub fn can_set(self, effect: Effect) -> bool {
        effect != Effect::Gate || self >= Self::CURRENT
    }

    /// Firmware 1.0.0 refuses the monitoring switch.
    pub fn can_monitor(self) -> bool {
        self >= Self::CURRENT
    }
}

impl std::fmt::Display for Firmware {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:x}.{:x}.{:x}",
            self.0 >> 8,
            self.0 >> 4 & 0xf,
            self.0 & 0xf
        )
    }
}

/// An output report, padded to the length its descriptor declares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command(Vec<u8>);

impl Command {
    fn new(report: u8, payload: &[u8]) -> Self {
        let len = match report {
            DSP => 28,
            METER => 14,
            DEVICE => 27,
            _ => unreachable!("unknown report {report}"),
        };
        assert!(payload.len() <= len, "payload too long for report {report}");
        let mut bytes = vec![0; len + 1];
        bytes[0] = report;
        bytes[1..=payload.len()].copy_from_slice(payload);
        Self(bytes)
    }

    pub fn get_effect(effect: Effect, param: u8) -> Self {
        Self::new(DSP, &[effect as u8, 3, param])
    }

    pub fn set_effect(effect: Effect, param: u8, value: &[u8]) -> Self {
        let mut payload = vec![effect as u8, 2, param];
        payload.extend_from_slice(value);
        Self::new(DSP, &payload)
    }

    pub fn get_device(param: DeviceParam) -> Self {
        Self::new(DEVICE, &[param as u8, 1])
    }

    pub fn set_device(param: DeviceParam, value: u8) -> Self {
        Self::new(DEVICE, &[param as u8, 0, value])
    }

    /// Sent every second, this keeps the button on mute. Firmware 1.1.0 turns every effect off when it
    /// stops for 3.5 seconds, and loads its saved switches at the first one.
    pub fn heartbeat() -> Self {
        Self::new(DEVICE, &[DeviceParam::Heartbeat as u8, 0])
    }

    pub fn poll_mute() -> Self {
        Self::get_device(DeviceParam::Muted)
    }

    pub fn meter(stage: Stage) -> Self {
        Self::new(METER, &[stage as u8])
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    /// The data of `report` when it answers this command, or `Refused`.
    pub fn reply<'a>(&self, report: &'a [u8]) -> Option<Result<&'a [u8], Refused>> {
        let [id, echo, status, data @ ..] = report else {
            return None;
        };
        if *id != self.0[0] - 1 || *echo != self.0[1] {
            return None;
        }
        Some(if *status == ACCEPTED {
            Ok(data)
        } else {
            Err(Refused)
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the mic refused the command")
    }
}
impl std::error::Error for Refused {}

/// The reads a RØDE app makes at connect. They switch the button from monitoring to mute.
pub fn arm() -> impl Iterator<Item = Command> {
    let pages = [
        (Effect::Compressor, 6),
        (Effect::Gate, 7),
        (Effect::Exciter, 4),
        (Effect::BigBottom, 3),
    ];
    pages
        .into_iter()
        .flat_map(|(effect, count)| (0..count).map(move |p| Command::get_effect(effect, p)))
}

/// What [`Command::meter`] reads: the peaks before and after a stage since the last read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Stage {
    Compressor = 0,
    Gate = 1,
    /// The exciter and Big Bottom, whose output is the finished signal.
    Last = 2,
}

/// Peaks before and after a stage, 0.0 to 1.0.
pub fn parse_meter(data: &[u8]) -> Option<[f32; 2]> {
    let word = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let level = |raw: u32| (raw as f64 / 2f64.powi(31)).min(1.0) as f32;
    Some([level(word(0)?), level(word(4)?)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_padded_to_the_report_length() {
        let c = Command::set_effect(Effect::Gate, 1, &[0x8f, 0x02]);
        assert_eq!(c.bytes().len(), 29);
        assert_eq!(&c.bytes()[..7], &[4, 1, 2, 1, 0x8f, 0x02, 0]);
        assert_eq!(Command::poll_mute().bytes()[..3], [8, 8, 1]);
        assert_eq!(Command::heartbeat().bytes()[..3], [8, 6, 0]);
        assert_eq!(Command::poll_mute().bytes().len(), 28);
    }

    #[test]
    fn replies_match_report_and_echo() {
        let c = Command::get_effect(Effect::Gate, 1);
        assert_eq!(c.reply(&[3, 1, 0x41, 0x8f, 2]), Some(Ok(&[0x8f, 2][..])));
        assert_eq!(c.reply(&[3, 1, 0x4e, 0]), Some(Err(Refused)));
        assert_eq!(c.reply(&[3, 0, 0x41, 0]), None);
        assert_eq!(c.reply(&[7, 1, 0x41, 0]), None);
        assert_eq!(c.reply(&[3]), None);
    }

    #[test]
    fn the_arming_sweep_has_twenty_reads() {
        assert_eq!(arm().count(), 20);
    }

    #[test]
    fn firmware_versions_read_like_rodes() {
        assert_eq!(Firmware(0x0110).to_string(), "1.1.0");
        assert_eq!(Firmware(0x0100).to_string(), "1.0.0");
    }

    #[test]
    fn meter_full_scale_is_two_to_the_31() {
        let [l, r] = parse_meter(&[0, 0, 0, 0x80, 0, 0, 0, 0x40]).unwrap();
        assert_eq!((l, r), (1.0, 0.5));
        assert_eq!(parse_meter(&[0; 5]), None);
    }
}

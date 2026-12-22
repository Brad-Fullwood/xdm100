//! Voice effects as a list of dials, shared by the pedals and the pads that change the voice.
use xdm100_core::{
    mixer::{Echo, Megaphone, Reverb, Robot, Room, Voice},
    settings::Spec,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pedal {
    Reverb,
    Echo,
    Pitch,
    Robot,
    Megaphone,
    Disguise,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VoiceParam {
    ReverbMix,
    ReverbLowCut,
    ReverbHighCut,
    EchoMix,
    EchoDelay,
    EchoDecay,
    EchoLowCut,
    EchoHighCut,
    RobotMix,
    MegaphoneMix,
    MegaphoneDrive,
    Pitch,
}

pub const ROOMS: [(Room, &str); 5] = [
    (Room::SmallRoom, "Small room"),
    (Room::MediumRoom, "Medium room"),
    (Room::LargeRoom, "Large room"),
    (Room::SmallHall, "Small hall"),
    (Room::LargeHall, "Large hall"),
];

impl Pedal {
    pub const ALL: [Self; 6] = [
        Self::Reverb,
        Self::Echo,
        Self::Pitch,
        Self::Robot,
        Self::Megaphone,
        Self::Disguise,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Reverb => "Reverb",
            Self::Echo => "Echo",
            Self::Pitch => "Pitch",
            Self::Robot => "Robot",
            Self::Megaphone => "Megaphone",
            Self::Disguise => "Disguise",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Self::Reverb => "Puts your voice in a room or a hall.",
            Self::Echo => "Repeats what you say, quieter each time.",
            Self::Pitch => "Makes your voice deeper or higher.",
            Self::Robot => "A flat, metallic robot voice.",
            Self::Megaphone => "Thin and distorted, like a loudhailer.",
            Self::Disguise => "Hides who is talking. No settings.",
        }
    }

    pub fn params(self) -> &'static [VoiceParam] {
        use VoiceParam::*;
        match self {
            Self::Reverb => &[ReverbMix, ReverbLowCut, ReverbHighCut],
            Self::Echo => &[EchoMix, EchoDelay, EchoDecay, EchoLowCut, EchoHighCut],
            Self::Pitch => &[Pitch],
            Self::Robot => &[RobotMix],
            Self::Megaphone => &[MegaphoneMix, MegaphoneDrive],
            Self::Disguise => &[],
        }
    }

    pub fn is_on(self, voice: &Voice) -> bool {
        match self {
            Self::Reverb => voice.reverb.is_some(),
            Self::Echo => voice.echo.is_some(),
            Self::Pitch => voice.pitch.is_some(),
            Self::Robot => voice.robot.is_some(),
            Self::Megaphone => voice.megaphone.is_some(),
            Self::Disguise => voice.disguise,
        }
    }

    pub fn set_on(self, voice: &mut Voice, on: bool) {
        match self {
            Self::Reverb => voice.reverb = on.then(Reverb::default),
            Self::Echo => voice.echo = on.then(Echo::default),
            // Pitch 0 changes nothing, so switching it on would seem to do nothing.
            Self::Pitch => voice.pitch = on.then_some(-4.0),
            Self::Robot => voice.robot = on.then(Robot::default),
            Self::Megaphone => voice.megaphone = on.then(Megaphone::default),
            Self::Disguise => voice.disguise = on,
        }
    }
}

impl VoiceParam {
    pub fn spec(self) -> Spec {
        let linear = |label, unit, min, max, default| Spec {
            label,
            unit,
            min,
            max,
            default,
            log: false,
        };
        let log = |label, min, max, default| Spec {
            label,
            unit: "Hz",
            min,
            max,
            default,
            log: true,
        };
        match self {
            Self::ReverbMix | Self::EchoMix => linear("Amount", "%", 0.0, 100.0, 35.0),
            Self::ReverbLowCut | Self::EchoLowCut => log("Low cut", 20.0, 2000.0, 120.0),
            Self::ReverbHighCut | Self::EchoHighCut => log("High cut", 1000.0, 20000.0, 8000.0),
            Self::EchoDelay => linear("Delay", "ms", 20.0, 1000.0, 300.0),
            Self::EchoDecay => linear("Repeats", "%", 0.0, 95.0, 40.0),
            Self::RobotMix | Self::MegaphoneMix => linear("Amount", "%", 0.0, 100.0, 100.0),
            Self::MegaphoneDrive => linear("Distortion", "%", 0.0, 100.0, 60.0),
            Self::Pitch => linear("Semitones", "st", -12.0, 12.0, 0.0),
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Self::ReverbMix | Self::EchoMix | Self::RobotMix | Self::MegaphoneMix => {
                "How much of the effect is mixed with your own voice."
            }
            Self::ReverbLowCut | Self::EchoLowCut => {
                "Keeps bass below this out of the effect, so it does not get boomy."
            }
            Self::ReverbHighCut | Self::EchoHighCut => {
                "Keeps treble above this out of the effect, so it sounds softer."
            }
            Self::EchoDelay => "The time between one repeat and the next.",
            Self::EchoDecay => "How long the repeats carry on. Higher is longer.",
            Self::MegaphoneDrive => "How broken up the megaphone sounds.",
            Self::Pitch => "Left is deeper, right is higher. 12 semitones is one octave.",
        }
    }

    /// `None` while the effect is off.
    pub fn get(self, voice: &Voice) -> Option<f64> {
        let (reverb, echo) = (voice.reverb.as_ref(), voice.echo.as_ref());
        let megaphone = voice.megaphone.as_ref();
        match self {
            Self::ReverbMix => reverb.map(|r| r.mix * 100.0),
            Self::ReverbLowCut => reverb.map(|r| r.low_cut),
            Self::ReverbHighCut => reverb.map(|r| r.high_cut),
            Self::EchoMix => echo.map(|e| e.mix * 100.0),
            Self::EchoDelay => echo.map(|e| e.delay * 1000.0),
            Self::EchoDecay => echo.map(|e| e.decay * 100.0),
            Self::EchoLowCut => echo.map(|e| e.low_cut),
            Self::EchoHighCut => echo.map(|e| e.high_cut),
            Self::RobotMix => voice.robot.as_ref().map(|r| r.mix * 100.0),
            Self::MegaphoneMix => megaphone.map(|m| m.mix * 100.0),
            Self::MegaphoneDrive => megaphone.map(|m| m.drive * 100.0),
            Self::Pitch => voice.pitch,
        }
    }

    /// Does nothing while the effect is off.
    pub fn set(self, voice: &mut Voice, value: f64) {
        let field = match self {
            Self::ReverbMix => voice.reverb.as_mut().map(|r| (&mut r.mix, 0.01)),
            Self::ReverbLowCut => voice.reverb.as_mut().map(|r| (&mut r.low_cut, 1.0)),
            Self::ReverbHighCut => voice.reverb.as_mut().map(|r| (&mut r.high_cut, 1.0)),
            Self::EchoMix => voice.echo.as_mut().map(|e| (&mut e.mix, 0.01)),
            Self::EchoDelay => voice.echo.as_mut().map(|e| (&mut e.delay, 0.001)),
            Self::EchoDecay => voice.echo.as_mut().map(|e| (&mut e.decay, 0.01)),
            Self::EchoLowCut => voice.echo.as_mut().map(|e| (&mut e.low_cut, 1.0)),
            Self::EchoHighCut => voice.echo.as_mut().map(|e| (&mut e.high_cut, 1.0)),
            Self::RobotMix => voice.robot.as_mut().map(|r| (&mut r.mix, 0.01)),
            Self::MegaphoneMix => voice.megaphone.as_mut().map(|m| (&mut m.mix, 0.01)),
            Self::MegaphoneDrive => voice.megaphone.as_mut().map(|m| (&mut m.drive, 0.01)),
            Self::Pitch => voice.pitch.as_mut().map(|p| (p, 1.0)),
        };
        if let Some((field, scale)) = field {
            *field = value * scale;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_dial_reads_back_what_it_wrote() {
        let mut voice = Voice::default();
        for pedal in Pedal::ALL {
            for param in pedal.params() {
                param.set(&mut voice, 1.0);
                assert_eq!(param.get(&voice), None, "{param:?} while off");
            }
            pedal.set_on(&mut voice, true);
            assert!(pedal.is_on(&voice));
            for param in pedal.params() {
                let spec = param.spec();
                for value in [spec.min, spec.max] {
                    param.set(&mut voice, value);
                    assert!((param.get(&voice).unwrap() - value).abs() < 1e-6, "{param:?}");
                }
            }
        }
        for pedal in Pedal::ALL {
            pedal.set_on(&mut voice, false);
        }
        assert_eq!(voice, Voice::default());
    }
}

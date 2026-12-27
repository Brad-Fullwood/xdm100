//! Finds the program that is in a call.
use xdm100_audio::programs::{Node, Programs};
use xdm100_core::{calls::CallSettings, gain};

/// The sound of a call.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// The entry of [`CallSettings::apps`] it goes by.
    pub app: String,
    /// It records right now. If not, it has lost its microphone and waits for another.
    pub recording: bool,
    /// PipeWire's number for the stream that records.
    pub stream: u32,
    /// Serial of the microphone to listen to.
    pub mic: Option<String>,
    /// That is the XDM-100.
    pub xdm100: bool,
    /// The microphone it records from in place of an XDM-100 that is there. Empty when it has no name.
    pub other_mic: Option<String>,
    /// The program gets it through the mixer.
    pub mixed: bool,
    /// Serials of its playback streams.
    pub playback: Vec<String>,
    /// Its processes.
    pub pids: Vec<u32>,
}

/// The call of `app`, or any when `app` is `None`. `about` says what else a process is known by.
pub fn find(
    programs: &Programs,
    settings: &CallSettings,
    app: Option<&str>,
    about: impl Fn(u32) -> Option<String>,
) -> Option<Found> {
    let entry = |node: &Node| {
        if node.is_ours() || !node.class.starts_with("Stream/") {
            return None;
        }
        [&node.app, &node.binary, &node.name]
            .into_iter()
            .find_map(|name| settings.call_app(name))
            .map(str::to_owned)
            .or_else(|| settings.call_app(&about(node.pid?)?).map(str::to_owned))
            .filter(|entry| app.is_none_or(|app| app == entry))
    };
    // Something that records what the loudspeakers play is not in a call.
    let is_mic = |node: &Node| node.class.starts_with("Audio/Source") || node.class == "Audio/Duplex";
    let calls = programs.nodes.iter().filter(|(_, node)| node.class == "Stream/Input/Audio").filter_map(|(id, node)| {
        let linked: Vec<&Node> = programs.sources(*id).collect();
        let recording = node.running && linked.iter().any(|n| is_mic(n));
        (recording || linked.is_empty()).then_some(())?;
        Some((recording, (*id, node), entry(node)?, linked.into_iter().find(|n| is_mic(n))))
    });
    let (recording, (id, stream), app, linked) = calls.max_by_key(|(recording, ..)| *recording)?;
    let of_call = |node: &&Node| {
        let same_process = node.pid.is_some() && node.pid == stream.pid && node.binary == stream.binary;
        !node.is_ours() && (same_process || entry(node).as_ref() == Some(&app))
    };
    let own = |node: &Node| node.name.starts_with(gain::NODE);
    let mixed = linked.is_some_and(Node::is_ours);
    // Through the mixer you may come with music and pads, so listen to the microphone itself.
    let direct = programs.nodes.values().find(|n| own(n) && is_mic(n)).filter(|_| mixed);
    let mic = direct.or(linked);
    let there = programs.nodes.values().any(|n| own(n) && is_mic(n));
    Some(Found {
        recording,
        stream: id,
        xdm100: mic.is_some_and(own),
        other_mic: mic.filter(|n| recording && there && !own(n) && !n.is_ours()).map(|n| n.description.clone()),
        mic: mic.map(|n| n.serial.clone()),
        mixed,
        playback: programs
            .nodes
            .values()
            .filter(|n| n.class == "Stream/Output/Audio")
            .filter(of_call)
            .map(|n| n.serial.clone())
            .collect(),
        pids: programs.nodes.values().filter(of_call).filter_map(|n| n.pid).collect(),
        app,
    })
}

/// Many programs are Electron underneath and call their sound "Chromium". Their data folder has
/// their own name.
pub fn data_folder(pid: u32) -> Option<String> {
    let line = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let line = String::from_utf8_lossy(&line).into_owned();
    let folder = line.split('\0').find_map(|arg| arg.strip_prefix("--user-data-dir="))?;
    Some(folder.trim_end_matches('/').rsplit('/').next()?.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(class: &str, name: &str, app: &str, pid: u32) -> Node {
        Node {
            serial: format!("s-{name}"),
            class: class.into(),
            name: name.into(),
            description: format!("About {name}"),
            app: app.into(),
            binary: "electron".into(),
            pid: Some(pid),
            running: true,
        }
    }

    const IN: &str = "Stream/Input/Audio";
    const OUT: &str = "Stream/Output/Audio";

    fn programs(nodes: Vec<Node>, links: &[[u32; 2]]) -> Programs {
        Programs {
            checked: true,
            nodes: (0..).zip(nodes).collect(),
            links: (100..).zip(links.iter().copied()).collect(),
        }
    }

    fn any(programs: &Programs) -> Option<Found> {
        find(programs, &CallSettings::default(), None, |pid| (pid == 7).then(|| "teams-for-linux".into()))
    }

    fn xdm() -> Node {
        node("Audio/Source", &format!("{}1-00.mono-fallback", gain::NODE), "", 0)
    }

    #[test]
    fn an_electron_call_is_known_by_its_data_folder_and_brings_its_playback() {
        let programs = programs(
            vec![
                xdm(),
                node(IN, "RecordStream", "Chromium", 7),
                node(OUT, "Playback", "Chromium", 7),
                node(OUT, "Playback 2", "Chromium", 8),
            ],
            &[[0, 1]],
        );
        let call = any(&programs).unwrap();
        assert_eq!((call.app.as_str(), call.recording, call.xdm100, call.mixed), ("teams", true, true, false));
        assert_eq!(call.playback, ["s-Playback"]);
        assert_eq!(call.pids, [7, 7]);
        // The packaged one says its name.
        let named = Programs { nodes: (0..).zip([xdm(), node(IN, "Chromium input", "Teams for Linux", 1)]).collect(), ..programs };
        assert_eq!(any(&named).unwrap().app, "teams");
    }

    #[test]
    fn recording_the_loudspeakers_or_with_our_own_streams_is_no_call() {
        let sink = node("Audio/Sink", "speakers", "", 0);
        assert_eq!(any(&programs(vec![sink, node(IN, "x", "zoom", 1)], &[[0, 1]])), None);
        assert_eq!(any(&programs(vec![xdm(), node(IN, "teams", "XDM-100", 1)], &[[0, 1]])), None);
        assert_eq!(any(&programs(vec![xdm(), node(IN, "x", "Brave", 1)], &[[0, 1]])), None);
        let mut paused = node(IN, "x", "zoom", 1);
        paused.running = false;
        assert_eq!(any(&programs(vec![xdm(), paused], &[[0, 1]])), None);
    }

    #[test]
    fn a_call_waits_for_a_new_mic_and_one_through_the_mixer_hears_the_xdm100() {
        let zoom = || node(IN, "x", "zoom", 1);
        let waiting = any(&programs(vec![xdm(), zoom()], &[])).unwrap();
        assert_eq!((waiting.recording, waiting.mic), (false, None));
        let mixer = node("Audio/Source/Virtual", "unify_chat_mic", "XDM-100", 2);
        let call = any(&programs(vec![mixer, zoom(), xdm()], &[[0, 1]])).unwrap();
        assert!(call.mixed && call.xdm100 && call.recording);
        assert_eq!(call.mic, Some(xdm().serial));
        let laptop = node("Audio/Source", "alsa_input.pci", "", 0);
        let call = any(&programs(vec![laptop, zoom(), xdm()], &[[0, 1]])).unwrap();
        assert_eq!((call.mic.as_deref(), call.xdm100), (Some("s-alsa_input.pci"), false));
    }

    #[test]
    fn another_mic_is_named_only_while_the_xdm100_is_there_and_not_used() {
        let zoom = || node(IN, "x", "zoom", 1);
        let laptop = || node("Audio/Source", "laptop", "", 0);
        let other = |nodes, links: &[[u32; 2]]| any(&programs(nodes, links)).unwrap().other_mic;
        assert_eq!(other(vec![laptop(), zoom(), xdm()], &[[0, 1]]).as_deref(), Some("About laptop"));
        assert_eq!(other(vec![laptop(), zoom()], &[[0, 1]]), None, "the XDM-100 is unplugged");
        assert_eq!(other(vec![laptop(), zoom(), xdm()], &[[2, 1]]), None);
        assert_eq!(other(vec![laptop(), zoom(), xdm()], &[]), None, "it waits for a microphone");
        // Through the mixer, or through the studio sound.
        for class in ["Audio/Source/Virtual", "Audio/Source/Internal"] {
            assert_eq!(other(vec![node(class, "unify_x", "XDM-100", 2), zoom(), xdm()], &[[0, 1]]), None);
        }
    }
}

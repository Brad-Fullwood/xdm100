//! Lists the programs that are playing sound or using a microphone, from `pw-dump` output.

use crate::{
    gain,
    ipc::{AppStream, Hears, Listener},
    mixer::{Mix, Virtual},
};
use serde_json::Value;
use std::collections::HashMap;

/// The PipeWire tools can wait indefinitely for a stopped server. std::process has no
/// deadline for output(), so let coreutils stop the whole helper, including its pipes.
pub fn pipewire_command(program: &str) -> std::process::Command {
    let mut command = std::process::Command::new("timeout");
    command.args(["--kill-after=1s", "6s", program]);
    command
}

/// The studio sound that takes the place of the mic, see `docs/audio.md`.
pub const STUDIO_NODE: &str = "unify_studio";
/// This temporary source emits only zeros to start PulseAudio clients.
pub const INTRO_NODE: &str = "unify_studio_start";

/// The nodes and links of a `pw-dump` dump.
struct Graph<'a> {
    /// Node id and properties.
    nodes: HashMap<u64, &'a Value>,
    /// Output node and input node.
    links: Vec<(u64, u64)>,
}

impl<'a> Graph<'a> {
    fn new(objects: &'a [Value]) -> Self {
        let mut graph = Self { nodes: HashMap::new(), links: vec![] };
        for obj in objects {
            let info = &obj["info"];
            match obj["type"].as_str() {
                Some("PipeWire:Interface:Node") => {
                    if let Some(id) = obj["id"].as_u64() {
                        graph.nodes.insert(id, &info["props"]);
                    }
                }
                Some("PipeWire:Interface:Link") => {
                    let end = |key: &str| info[key].as_u64();
                    graph.links.extend(end("output-node-id").zip(end("input-node-id")));
                }
                _ => {}
            }
        }
        graph
    }

    /// Streams of other programs with this media class. Ours are left out.
    fn streams(&self, class: &str) -> impl Iterator<Item = (u64, &'a Value)> {
        self.nodes.iter().map(|(id, props)| (*id, *props)).filter(move |(_, props)| {
            props["media.class"] == class
                && props["application.name"] != "XDM-100"
                && !node_name(props).starts_with("unify_")
        })
    }
}

fn node_name(props: &Value) -> &str {
    props["node.name"].as_str().unwrap_or_default()
}

fn program_name(props: &Value) -> &str {
    let text = |key: &str| props[key].as_str().filter(|s| !s.is_empty());
    // Chromium names its streams "Brave input".
    let name = text("application.name").map(|name| name.strip_suffix(" input").unwrap_or(name));
    let binary = text("application.process.binary");
    // Spotify, ChatGPT and others are Chromium underneath and only the program file has their name.
    name.filter(|name| *name != "Chromium" || binary.is_none()).or(binary).unwrap_or(node_name(props))
}

/// Programs that are playing sound and programs that are using a microphone, from the output of
/// `pw-dump`. Both are sorted by name then id.
pub fn parse_programs(dump: &str) -> serde_json::Result<(Vec<AppStream>, Vec<Listener>)> {
    let objects: Vec<Value> = serde_json::from_str(dump)?;
    let graph = Graph::new(&objects);

    let mut apps: Vec<AppStream> = graph
        .streams("Stream/Output/Audio")
        .map(|(id, props)| {
            let name = program_name(props).to_owned();
            let media = props["media.name"].as_str().filter(|m| *m != name).unwrap_or_default();
            let target = graph.links.iter().find(|(from, _)| *from == id);
            let to = target
                .and_then(|(_, to)| graph.nodes.get(to))
                .and_then(|p| Virtual::ALL.into_iter().find(|v| v.pipewire_name() == node_name(p)));
            AppStream { id: id as u32, media: media.to_owned(), name, to }
        })
        .collect();
    apps.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));

    let mut listeners: Vec<Listener> = graph
        .streams("Stream/Input/Audio")
        .filter_map(|(id, props)| {
            let sources = graph.links.iter().filter(|(_, to)| *to == id).filter_map(|(from, _)| graph.nodes.get(from));
            // Privacy silences only our outputs. A direct link to the XDM-100 prevents
            // confirmation. A second microphone still matters even if the studio is linked too.
            let input = |p: &Value| p["media.class"].as_str().is_some_and(|c| c.starts_with("Audio/Source") || c == "Audio/Duplex");
            let from = sources.max_by_key(|p| {
                let source = node_name(p);
                if source.starts_with(gain::NODE) { 4 }
                else if source == INTRO_NODE { 0 }
                else if source == STUDIO_NODE { 2 }
                else if Mix::ALL.into_iter().any(|m| m.pipewire_name() == Some(source)) { 1 }
                else if input(p) { 3 }
                else { 0 }
            })?;
            let source = node_name(from);
            let plain = source.starts_with(gain::NODE);
            let hears = if plain || source == STUDIO_NODE {
                Hears::Xdm100
            } else if let Some(mix) = Mix::ALL.into_iter().find(|m| m.pipewire_name() == Some(source)) {
                Hears::Mix(mix)
            } else if source != INTRO_NODE && input(from) {
                Hears::Other(from["node.description"].as_str().unwrap_or(source).to_owned())
            } else {
                return None;
            };
            Some(Listener { id: id as u32, name: program_name(props).to_owned(), hears, plain })
        })
        .collect();
    listeners.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    Ok((apps, listeners))
}

/// The full name of the first node whose name starts with `prefix`.
pub fn find_node(dump: &str, prefix: &str) -> serde_json::Result<Option<String>> {
    let objects: Vec<Value> = serde_json::from_str(dump)?;
    let names = objects.iter().filter_map(|o| o["info"]["props"]["node.name"].as_str());
    Ok(names.into_iter().find(|name| name.starts_with(prefix)).map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = r#"[
      {"id": 30, "type": "PipeWire:Interface:Node", "info": {"props": {
        "node.name": "unify_music", "media.class": "Audio/Sink"}}},
      {"id": 31, "type": "PipeWire:Interface:Node", "info": {"props": {
        "node.name": "alsa_output.usb-headphones", "media.class": "Audio/Sink"}}},
      {"id": 40, "type": "PipeWire:Interface:Node", "info": {"props": {
        "node.name": "Firefox", "application.name": "Firefox",
        "media.class": "Stream/Output/Audio", "media.name": "YouTube video"}}},
      {"id": 41, "type": "PipeWire:Interface:Node", "info": {"props": {
        "node.name": "Playback", "application.name": "Chromium", "application.process.binary": "spotify",
        "media.class": "Stream/Output/Audio", "media.name": "spotify"}}},
      {"id": 42, "type": "PipeWire:Interface:Node", "info": {"props": {
        "node.name": "unify_system", "application.name": "XDM-100",
        "media.class": "Stream/Output/Audio", "media.name": "Mixer: System"}}},
      {"id": 43, "type": "PipeWire:Interface:Node", "info": {"props": {
        "node.name": "xdm-monitor", "application.name": "XDM-100",
        "media.class": "Stream/Output/Audio", "media.name": "Monitor"}}},
      {"id": 44, "type": "PipeWire:Interface:Node", "info": {"props": {
        "node.name": "mic", "media.class": "Stream/Input/Audio"}}},
      {"id": 45, "type": "PipeWire:Interface:Node", "info": {"props": {
        "node.name": "Chromium", "application.name": "Chromium",
        "media.class": "Stream/Output/Audio", "media.name": "Chromium"}}},
      {"id": 50, "type": "PipeWire:Interface:Link", "info": {
        "output-node-id": 40, "input-node-id": 30}},
      {"id": 51, "type": "PipeWire:Interface:Link", "info": {
        "output-node-id": 41, "input-node-id": 31}}
    ]"#;

    #[test]
    fn lists_other_program_streams_with_their_channel() {
        let (apps, _) = parse_programs(DUMP).unwrap();
        assert_eq!(
            apps,
            vec![
                AppStream { id: 45, name: "Chromium".into(), media: String::new(), to: None },
                AppStream { id: 40, name: "Firefox".into(), media: "YouTube video".into(), to: Some(Virtual::Music) },
                AppStream { id: 41, name: "spotify".into(), media: String::new(), to: None },
            ]
        );
    }

    #[test]
    fn empty_dump_has_no_streams() {
        assert_eq!(parse_programs("[]").unwrap(), (vec![], vec![]));
    }

    #[test]
    fn lists_programs_that_use_a_microphone() {
        let node = |id: u32, class: &str, name: &str, app: &str| {
            serde_json::json!({"id": id, "type": "PipeWire:Interface:Node", "info": {"props": {
                "node.name": name, "media.class": class, "application.name": app,
                "node.description": format!("About {name}")}}})
        };
        let link = |from: u32, to: u32| {
            serde_json::json!({"id": from * 100 + to, "type": "PipeWire:Interface:Link",
                "info": {"output-node-id": from, "input-node-id": to}})
        };
        let mic = format!("{}SERIAL-00.mono-fallback", gain::NODE);
        let input = "Stream/Input/Audio";
        let dump = serde_json::json!([
            node(1, "Audio/Source", &mic, ""),
            node(2, "Audio/Source", "unify_chat_mic", "XDM-100"),
            node(3, "Audio/Source", "webcam", ""),
            node(5, "Audio/Source/Internal", STUDIO_NODE, "XDM-100"),
            node(6, "Audio/Source/Virtual", INTRO_NODE, "XDM-100"),
            node(7, "Audio/Duplex", "headset", ""),
            node(4, "Audio/Sink", "speakers", ""),
            node(10, input, "Brave input", "Brave input"),
            node(11, input, "teams", "Teams"),
            node(12, input, "obs", "OBS"),
            node(13, input, "visualiser", "Cava"),
            node(14, input, "unify_capture_xdm100", "XDM-100"),
            node(16, input, "zoom", "Zoom"),
            node(15, input, "idle", "Not connected"),
            link(1, 10), link(2, 11), link(3, 12), link(4, 13), link(1, 14), link(5, 16),
        ]);
        let (_, listeners) = parse_programs(&dump.to_string()).unwrap();
        let listener = |id, name: &str, hears| Listener { id, name: name.into(), hears, plain: id == 10 };
        assert_eq!(listeners, vec![
            listener(10, "Brave", Hears::Xdm100),
            listener(12, "OBS", Hears::Other("About webcam".into())),
            listener(11, "Teams", Hears::Mix(Mix::Chat)),
            listener(16, "Zoom", Hears::Xdm100),
        ]);
        for links in [[4, 3, 5, 1], [1, 5, 3, 4]] {
            let mut multiple = dump.clone();
            multiple.as_array_mut().unwrap().extend(links.map(|from| link(from, 15)));
            let (_, list) = parse_programs(&multiple.to_string()).unwrap();
            let client = list.iter().find(|l| l.id == 15).unwrap();
            assert!(client.plain && client.hears == Hears::Xdm100);
        }
        for (links, heard) in [
            ([5, 4, 6, 3], Hears::Other("About webcam".into())),
            ([7, 6, 2, 5], Hears::Other("About headset".into())),
            ([6, 5, 4, 6], Hears::Xdm100),
        ] {
            let mut multiple = dump.clone();
            multiple.as_array_mut().unwrap().extend(links.map(|from| link(from, 15)));
            let (_, list) = parse_programs(&multiple.to_string()).unwrap();
            let client = list.iter().find(|l| l.id == 15).unwrap();
            assert!(!client.plain && client.hears == heard);
        }
    }
}

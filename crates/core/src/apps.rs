//! Lists the programs that are playing sound, from `pw-dump` output.

use crate::{ipc::AppStream, mixer::Virtual};
use serde_json::Value;
use std::collections::HashMap;

/// Returns the program streams in a `pw-dump` dump, sorted by name then id.
///
/// Streams from our own `unify_*` nodes and from the XDM-100 app are left out.
/// `to` is the mixer channel the stream links into, or `None` when it links
/// to anything else (a real device, or nothing).
pub fn parse_app_streams(dump: &str) -> serde_json::Result<Vec<AppStream>> {
    let objects: Vec<Value> = serde_json::from_str(dump)?;

    let mut node_names: HashMap<u64, String> = HashMap::new();
    let mut streams: Vec<(u64, &Value)> = Vec::new();
    let mut links: HashMap<u64, u64> = HashMap::new();

    for obj in &objects {
        let kind = obj["type"].as_str().unwrap_or_default();
        let Some(id) = obj["id"].as_u64() else { continue };
        let info = &obj["info"];
        match kind {
            "PipeWire:Interface:Node" => {
                let props = &info["props"];
                let node_name = props["node.name"].as_str().unwrap_or_default();
                node_names.insert(id, node_name.to_string());
                let is_ours = node_name.starts_with("unify_")
                    || props["application.name"].as_str() == Some("XDM-100");
                if props["media.class"].as_str() == Some("Stream/Output/Audio") && !is_ours {
                    streams.push((id, props));
                }
            }
            "PipeWire:Interface:Link" => {
                if let (Some(out), Some(input)) =
                    (info["output-node-id"].as_u64(), info["input-node-id"].as_u64())
                {
                    links.entry(out).or_insert(input);
                }
            }
            _ => {}
        }
    }

    let mut apps: Vec<AppStream> = streams
        .into_iter()
        .map(|(id, props)| {
            let node_name = props["node.name"].as_str().unwrap_or_default();
            let name = props["application.name"]
                .as_str()
                .or_else(|| props["application.process.binary"].as_str())
                .unwrap_or(node_name)
                .to_string();
            let media = props["media.name"]
                .as_str()
                .filter(|m| *m != name)
                .unwrap_or_default()
                .to_string();
            let to = links
                .get(&id)
                .and_then(|input| node_names.get(input))
                .and_then(|target| Virtual::ALL.into_iter().find(|v| v.pipewire_name() == target));
            AppStream { id: id as u32, name, media, to }
        })
        .collect();
    apps.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    Ok(apps)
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
        "node.name": "spotify", "application.process.binary": "spotify",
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
        let apps = parse_app_streams(DUMP).unwrap();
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
        assert_eq!(parse_app_streams("[]").unwrap(), vec![]);
    }
}

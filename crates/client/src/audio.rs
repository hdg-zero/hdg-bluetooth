//! Profils audio, tenus par PipeWire : haute fidélité ou appel, et choix du codec.

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Audio {
    pub profiles: Vec<Profile>,
    /// Nom du profil actif.
    pub active: String,
    #[serde(skip)]
    card: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub label: String,
    #[serde(skip)]
    index: u32,
}

#[derive(Deserialize)]
struct Object {
    id: u32,
    #[serde(rename = "type")]
    kind: String,
    info: Option<Info>,
}

#[derive(Deserialize)]
struct Info {
    #[serde(default)]
    props: HashMap<String, serde_json::Value>,
    #[serde(default)]
    params: HashMap<String, Vec<serde_json::Value>>,
}

#[derive(Deserialize)]
struct RawProfile {
    index: u32,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    available: String,
}

/// Nom court d'un profil, à partir de la description anglaise de PipeWire.
fn label(profile: &RawProfile) -> String {
    let base = match profile.name.as_str() {
        "off" => return "Désactivé".to_owned(),
        name if name.starts_with("a2dp") => "Haute fidélité",
        name if name.starts_with("headset") => "Appel avec micro",
        _ => return profile.description.clone(),
    };
    let codec = profile.description.split("codec ").nth(1).map(|c| c.trim_end_matches(')'));
    codec.map_or_else(|| base.to_owned(), |codec| format!("{base} · {codec}"))
}

fn parse(dump: &[u8]) -> anyhow::Result<HashMap<String, Audio>> {
    let objects: Vec<Object> = serde_json::from_slice(dump).context("réponse de pw-dump")?;
    let mut found = HashMap::new();
    for object in objects.into_iter().filter(|o| o.kind.ends_with(":Device")) {
        let Some(mut info) = object.info else { continue };
        let Some(address) = info.props.get("api.bluez5.address").and_then(|a| a.as_str()) else { continue };
        let mut raw = |name: &str| -> Vec<RawProfile> {
            let values = info.params.remove(name).unwrap_or_default();
            values.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect()
        };
        let active = raw("Profile").pop().map(|p| p.name).unwrap_or_default();
        let mut profiles: Vec<RawProfile> = raw("EnumProfile");
        // « a2dp-sink » et « headset-head-unit » doublent la variante au codec préféré, listée à côté.
        let doubled = |p: &RawProfile, all: &[RawProfile]| {
            p.name != active && all.iter().any(|o| o.name != p.name && o.description == p.description)
        };
        let keep: Vec<bool> = profiles.iter().map(|p| p.available != "no" && !doubled(p, &profiles)).collect();
        let mut keep = keep.into_iter();
        profiles.retain(|_| keep.next().unwrap_or(false));
        let profiles = profiles.iter().map(|p| Profile { name: p.name.clone(), label: label(p), index: p.index });
        found.insert(address.to_owned(), Audio { profiles: profiles.collect(), active, card: object.id });
    }
    Ok(found)
}

/// Audio de chaque appareil connecté, par adresse.
pub async fn read() -> anyhow::Result<HashMap<String, Audio>> {
    let output = Command::new("pw-dump").arg("--no-colors").output().await.context("pw-dump")?;
    if !output.status.success() {
        bail!("PipeWire ne répond pas : {}", String::from_utf8_lossy(&output.stderr).trim());
    }
    parse(&output.stdout)
}

/// Active un profil, désigné par son nom ou par son libellé.
pub async fn select(address: &str, wanted: &str) -> anyhow::Result<()> {
    let audio = read().await?.remove(address).context("cet appareil n'a pas de profil audio actif")?;
    let profile = audio.profiles.iter().find(|p| p.name == wanted || p.label.eq_ignore_ascii_case(wanted));
    let profile = profile.with_context(|| {
        let names: Vec<_> = audio.profiles.iter().map(|p| p.name.as_str()).collect();
        format!("profil « {wanted} » inconnu, choix possibles : {}", names.join(", "))
    })?;
    let args = ["set-profile", &audio.card.to_string(), &profile.index.to_string()];
    let output = Command::new("wpctl").args(args).output().await.context("wpctl")?;
    if !output.status.success() {
        bail!("changement de profil refusé : {}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_are_read_from_pipewire() {
        let dump = r#"[
          {"id": 30, "type": "PipeWire:Interface:Node", "info": {"props": {}}},
          {"id": 54, "type": "PipeWire:Interface:Device", "info": {
            "props": {"device.api": "bluez5", "api.bluez5.address": "00:11:22:33:44:55"},
            "params": {
              "EnumProfile": [
                {"index": 0, "name": "off", "description": "Off", "available": "yes"},
                {"index": 1, "name": "a2dp-sink", "description": "High Fidelity Playback (A2DP Sink, codec SBC)"},
                {"index": 9, "name": "a2dp-sink-sbc", "description": "High Fidelity Playback (A2DP Sink, codec SBC)"},
                {"index": 8, "name": "a2dp-sink-aac", "description": "High Fidelity Playback (A2DP Sink, codec AAC)"},
                {"index": 5, "name": "headset-head-unit", "description": "Headset Head Unit (HSP/HFP, codec mSBC)"}
              ],
              "Profile": [{"index": 1, "name": "a2dp-sink", "description": ""}]
            }}}
        ]"#;
        let audio = parse(dump.as_bytes()).unwrap().remove("00:11:22:33:44:55").unwrap();
        assert_eq!((audio.active.as_str(), audio.card), ("a2dp-sink", 54));
        let labels: Vec<_> = audio.profiles.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(labels, ["Désactivé", "Haute fidélité · SBC", "Haute fidélité · AAC", "Appel avec micro · mSBC"]);
    }
}

//! Reading a sample instrument's config: the pool-wide settings and the
//! `zones` list (see the module docs for the fields).

use crate::module_config::{finite_f32, whole_number, whole_number_in, ConfigReader};
use crate::modules::sample_loading::check_entry_fields;

use super::controls::{held_release, LoopSpec, ZoneSpec};
use super::velocity::{parse_velocity_range, VelocityRange};
use super::{DEFAULT_RELEASE, DEFAULT_VOICE_COUNT, GROUPS, RELEASE, TYPE_ID, VOICE_COUNT};

/// The fields a `zones` entry takes.
const ZONE_FIELDS: &[&str] = &[
    "root_note",
    "key_range",
    "velocity_range",
    "asset",
    "level",
    "loop",
    "group",
    "loudness",
];

/// A sample instrument's config as read: its zones, voice count, release
/// and the group of zones it loads (`None` for all).
pub(super) struct Parsed {
    pub(super) specs: Vec<ZoneSpec>,
    pub(super) voices: usize,
    pub(super) release: f32,
    pub(super) groups: Option<String>,
}

/// Parses the `zones` list plus pool-wide settings. A missing or null
/// config builds an empty instrument (module type discovery constructs
/// every type with a null config).
pub(super) fn parse_config(config: &serde_json::Value) -> Result<Parsed, String> {
    let reader = ConfigReader::new(TYPE_ID, config);
    let voices = reader
        .int::<usize>(&VOICE_COUNT)
        .map_err(|error| error.to_string())?
        .unwrap_or(DEFAULT_VOICE_COUNT);

    let release = match reader.float(&RELEASE).map_err(|error| error.to_string())? {
        None => DEFAULT_RELEASE,
        Some(release) => held_release(release),
    };

    let groups = match config.get(GROUPS.key) {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(name)) => Some(name.clone()),
        Some(other) => return Err(format!("{TYPE_ID} 'groups' must be a name, got {other}")),
    };
    let Some(zones) = config.get("zones") else {
        let specs = Vec::new();
        let groups = chosen_group(groups, &specs)?;
        return Ok(Parsed {
            specs,
            voices,
            release,
            groups,
        });
    };
    let Some(entries) = zones.as_array() else {
        return Err("'zones' must be an array of zone objects".to_string());
    };

    let mut specs: Vec<ZoneSpec> = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let zone = entry
            .as_object()
            .ok_or_else(|| format!("zones[{}] must be an object", index))?;
        specs.push(parse_zone(zone, index, &reader)?);
    }
    let groups = chosen_group(groups, &specs)?;
    Ok(Parsed {
        specs,
        voices,
        release,
        groups,
    })
}

/// The group `groups` names, or `None` for `"all"` (and when unset),
/// refusing a name none of `specs` carries with the names they do.
pub(super) fn chosen_group(
    groups: Option<String>,
    specs: &[ZoneSpec],
) -> Result<Option<String>, String> {
    match groups {
        None => Ok(None),
        Some(name) if name == ALL_GROUPS => Ok(None),
        Some(name)
            if specs
                .iter()
                .any(|spec| spec.group.as_deref() == Some(&name)) =>
        {
            Ok(Some(name))
        }
        Some(name) => Err(unknown_group(&name, &group_names(specs))),
    }
}

/// What every group is called in `groups`.
pub(super) const ALL_GROUPS: &str = "all";

/// Every name `groups` takes for an instrument of zones `specs`:
/// `"all"`, then each group in the order its first zone is listed.
pub(super) fn group_names(specs: &[ZoneSpec]) -> Vec<String> {
    let mut names = vec![ALL_GROUPS.to_string()];
    for group in specs.iter().filter_map(|spec| spec.group.as_ref()) {
        if !names.contains(group) {
            names.push(group.clone());
        }
    }
    names
}

/// Refuses `name` for `groups`, listing the `names` it takes.
pub(super) fn unknown_group(name: &str, names: &[String]) -> String {
    format!(
        "{TYPE_ID} 'groups' takes \"{}\", not \"{name}\"",
        names.join("\", \"")
    )
}

fn parse_zone(
    zone: &serde_json::Map<String, serde_json::Value>,
    index: usize,
    reader: &ConfigReader,
) -> Result<ZoneSpec, String> {
    check_entry_fields(zone, &format!("zones[{index}]"), ZONE_FIELDS)?;
    let midi_note = |value, path: String| {
        whole_number_in::<u8>(value, 0, 127).map_err(|r| reader.refuse(&path, r).to_string())
    };
    let root_note = zone.get("root_note").ok_or_else(|| {
        format!(
            "zones[{}]: 'root_note' must be a MIDI note number 0..=127",
            index
        )
    })?;
    let root_note = midi_note(root_note, format!("zones[{index}].root_note"))?;

    let (key_low, key_high) = match zone.get("key_range") {
        // A zone without a range covers only its root note; other notes reach
        // it through nearest-zone resolution.
        None => (root_note, root_note),
        Some(value) => {
            let range = value
                .as_array()
                .filter(|range| range.len() == 2)
                .ok_or_else(|| format!("zones[{}]: 'key_range' must be [low, high]", index))?;
            let low = midi_note(&range[0], format!("zones[{index}].key_range[0]"))?;
            let high = midi_note(&range[1], format!("zones[{index}].key_range[1]"))?;
            if low > high {
                return Err(format!("zones[{}]: 'key_range' low exceeds high", index));
            }
            (low, high)
        }
    };

    let velocity = match zone.get("velocity_range") {
        Some(value) => parse_velocity_range(value, index, reader)?,
        None => VelocityRange::FULL,
    };

    let asset = zone
        .get("asset")
        .ok_or_else(|| format!("zones[{}] is missing 'asset'", index))?;
    let asset: crate::pkg::AudioAssetRef = serde_json::from_value(asset.clone())
        .map_err(|err| format!("zones[{}]: invalid asset reference: {}", index, err))?;
    let asset = match asset {
        crate::pkg::AudioAssetRef::Text(text) => text,
        crate::pkg::AudioAssetRef::Local { path } => path,
    };

    let level = match zone.get("level") {
        Some(value) => finite_f32(value).map_err(|r| {
            reader
                .refuse(&format!("zones[{index}].level"), r)
                .to_string()
        })?,
        None => 1.0,
    };

    let loudness = match zone.get("loudness") {
        None => None,
        Some(value) => match finite_f32(value) {
            Ok(loudness) if loudness > 0.0 => Some(loudness),
            _ => {
                return Err(format!(
                    "zones[{index}]: 'loudness' must be a positive number"
                ))
            }
        },
    };

    let loop_spec = zone
        .get("loop")
        .map(|value| parse_loop(value, index, reader))
        .transpose()?;

    let group = match zone.get("group") {
        None => None,
        Some(serde_json::Value::String(name)) if !name.is_empty() && name != ALL_GROUPS => {
            Some(name.clone())
        }
        Some(_) => {
            return Err(format!(
                "zones[{index}]: 'group' must be a name other than \"{ALL_GROUPS}\""
            ))
        }
    };

    Ok(ZoneSpec {
        root_note,
        key_low,
        key_high,
        velocity,
        asset,
        level,
        loop_spec,
        group,
        loudness,
    })
}

fn parse_loop(
    value: &serde_json::Value,
    index: usize,
    reader: &ConfigReader,
) -> Result<LoopSpec, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("zones[{}]: 'loop' must be an object", index))?;
    let frames = |key: &str| {
        object.get(key).map(|value| {
            whole_number::<u64>(value).map_err(|r| {
                reader
                    .refuse(&format!("zones[{index}].loop.{key}"), r)
                    .to_string()
            })
        })
    };
    let start_frames = frames("start_frames")
        .ok_or_else(|| format!("zones[{}]: loop is missing 'start_frames'", index))??;
    let end_frames = frames("end_frames")
        .ok_or_else(|| format!("zones[{}]: loop is missing 'end_frames'", index))??;
    let crossfade_frames = frames("crossfade_frames").transpose()?.unwrap_or(0);
    if end_frames <= start_frames {
        return Err(format!(
            "zones[{}]: loop end_frames must be greater than start_frames",
            index
        ));
    }
    Ok(LoopSpec {
        start_frames,
        end_frames,
        crossfade_frames,
    })
}

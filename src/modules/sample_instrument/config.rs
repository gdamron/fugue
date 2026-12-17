//! Reading a sample instrument's config: the pool-wide settings and the
//! `zones` list (see the module docs for the fields).

use crate::module_config::{finite_f32, whole_number, whole_number_in, ConfigReader};
use crate::modules::sample_loading::check_entry_fields;

use super::controls::{held_release, LoopSpec, ZoneSpec};
use super::loading::Loading;
use super::velocity::{parse_velocity_range, VelocityRange};
use super::{DEFAULT_RELEASE, DEFAULT_VOICE_COUNT, RELEASE, TYPE_ID, VOICE_COUNT};

/// The fields a `zones` entry takes.
const ZONE_FIELDS: &[&str] = &[
    "root_note",
    "key_range",
    "velocity_range",
    "asset",
    "level",
    "loop",
];

/// An instrument's config as read.
pub(super) struct Parsed {
    pub(super) specs: Vec<ZoneSpec>,
    pub(super) voices: usize,
    pub(super) release: f32,
    pub(super) loading: Loading,
}

/// Parses the `zones` list plus pool-wide settings. A missing or null
/// config builds an empty instrument (module type discovery constructs
/// every type with a null config).
pub(super) fn parse_config(config: &serde_json::Value) -> Result<Parsed, String> {
    let loading = Loading::parse(config.get("loading"))?;
    let (specs, voices, release) = parse_zones(config)?;
    Ok(Parsed {
        specs,
        voices,
        release,
        loading,
    })
}

fn parse_zones(config: &serde_json::Value) -> Result<(Vec<ZoneSpec>, usize, f32), String> {
    let reader = ConfigReader::new(TYPE_ID, config);
    let voices = reader
        .int::<usize>(&VOICE_COUNT)
        .map_err(|error| error.to_string())?
        .unwrap_or(DEFAULT_VOICE_COUNT);

    let release = match reader.float(&RELEASE).map_err(|error| error.to_string())? {
        None => DEFAULT_RELEASE,
        Some(release) => held_release(release),
    };

    let Some(zones) = config.get("zones") else {
        return Ok((Vec::new(), voices, release));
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
    Ok((specs, voices, release))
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

    let loop_spec = zone
        .get("loop")
        .map(|value| parse_loop(value, index, reader))
        .transpose()?;

    Ok(ZoneSpec {
        root_note,
        key_low,
        key_high,
        velocity,
        asset,
        level,
        loop_spec,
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

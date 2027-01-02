//! Builds a sample instrument from its config.

use super::config::{self, parse_config};
use super::{controls, SampleInstrument, GROUPS, RELEASE, TYPE_ID, VOICE_COUNT};
use crate::factory::{ModuleBuildResult, ModuleFactory};
use crate::module_config::ConfigKey;

/// The `sample_instrument` type. Building reads and decodes the recording of
/// every zone that can sound.
pub struct SampleInstrumentFactory;

impl ModuleFactory for SampleInstrumentFactory {
    fn type_id(&self) -> &'static str {
        TYPE_ID
    }

    fn port_descriptions(&self) -> crate::PortDescriptions {
        crate::PortDescriptions {
            inputs: &[(
                "note_off",
                "Which note ends, from a note_player's note_off, so that chords hold; \
                 with nothing wired, the gate's fall ends the latest note",
            )],
            ..crate::PortDescriptions::NONE
        }
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        const { &[VOICE_COUNT, RELEASE, ConfigKey::json("zones"), GROUPS] }
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        build(sample_rate, config, true)
    }

    /// Its controls are the same whatever it loads, so a probe loads none.
    fn build_for_probe(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        build(sample_rate, config, false)
    }
}

/// An instrument built from `config`, loading the recordings of the zones
/// that can sound unless `load` is false (see [`controls::build`]).
fn build(
    sample_rate: u32,
    config: &serde_json::Value,
    load: bool,
) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
    let config::Parsed {
        specs,
        voices,
        release,
        groups,
    } = parse_config(config)?;
    let built = controls::build(sample_rate, release, &specs, groups.as_deref(), load)?;
    // A recorded `level.N` write is later than the zone's authored
    // level, so it wins; a `root_note.N` is refused, as a live write is.
    crate::factory::apply_control_keys(&built.surface, config, |key| {
        key.starts_with("level.") || key.starts_with("root_note.")
    })?;
    let instrument = SampleInstrument::new(
        built.table,
        built.cells,
        &specs,
        (built.audio, built.sounding),
        voices,
        sample_rate,
    );

    Ok(ModuleBuildResult::module(instrument).with_controls(built.surface))
}

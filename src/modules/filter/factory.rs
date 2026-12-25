//! Building filters from an invention's config.

use super::controls::TABLE;
use super::Filter;
use crate::factory::{apply_control_keys, start_floats, ModuleBuildResult, ModuleFactory};
use crate::module_config::{ConfigKey, ConfigReader};

/// Controls a config may also start, by their own names.
const EQ_CONTROL_KEYS: &[&str] = &["boost", "q", "bypass", "slope"];

/// Factory for constructing Filter modules from configuration.
pub struct FilterFactory;

const TYPE_ID: &str = "filter";
const CONFIG_KEYS: &[ConfigKey] = &[
    ConfigKey::float("cutoff"),
    ConfigKey::float("resonance"),
    ConfigKey::float("cutoff_mod_depth"),
];

impl ModuleFactory for FilterFactory {
    fn type_id(&self) -> &'static str {
        TYPE_ID
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        CONFIG_KEYS
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let reader = ConfigReader::new(TYPE_ID, config);
        let (cells, surface) = start_floats(&TABLE, &reader, CONFIG_KEYS)?;
        // Only text names a filter type; anything else leaves the
        // default.
        let named = config
            .get("filter_type")
            .is_some_and(|value| value.is_string());
        apply_control_keys(&surface, config, |key| {
            (named && key == "filter_type") || EQ_CONTROL_KEYS.contains(&key)
        })?;
        let filter = Filter::with_cells(sample_rate, cells);

        Ok(ModuleBuildResult::module(filter).with_controls(surface))
    }
}

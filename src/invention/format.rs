//! Declarative invention file format for defining synthesis setups.
//!
//! Inventions are JSON documents that describe modules and their connections.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

mod parsed;
pub(super) mod partial_range;
pub(crate) use partial_range::refuse_partial_ranges;
#[cfg(test)]
mod parsed_tests;
#[cfg(test)]
mod partial_range_tests;

/// A complete invention document defining a modular synthesis setup.
///
/// Inventions can be loaded from JSON files or strings and define
/// the modules to instantiate and how they connect together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct Invention {
    /// Version of the invention format, a string such as "1.0.0".
    #[serde(default = "default_version", deserialize_with = "parsed::version")]
    pub version: String,

    /// The oldest Fugue core, `YYYY.M.P`, that reads every field this
    /// document uses. A core older than this refuses the document instead
    /// of dropping what it does not know; saving writes the minimum the
    /// document's features need. Omitted when nothing needs it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::core_version::deserialize_minimum"
    )]
    #[cfg_attr(feature = "rpc-schema", schemars(with = "Option<String>"))]
    pub minimum_core_version: Option<super::core_version::CoreVersion>,

    /// Optional title for the invention.
    #[serde(default)]
    pub title: Option<String>,

    /// Optional description of the invention.
    #[serde(default)]
    pub description: Option<String>,

    /// Everyday words the invention, or the development it defines, is
    /// found by, at most [`super::keywords::MAX_KEYWORDS`] (see
    /// [`super::keywords`]). Omitted when empty, so a document without
    /// them saves as it always has.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "super::keywords::deserialize"
    )]
    pub keywords: Vec<String>,

    /// Development definitions available to modules in this document.
    #[serde(default)]
    pub developments: Vec<DevelopmentSpec>,

    /// Shared assets available to module configuration via `$asset` references.
    #[serde(default)]
    pub assets: BTreeMap<String, AssetSpec>,

    /// The modules in this invention.
    pub modules: Vec<ModuleSpec>,

    /// Connections between modules.
    pub connections: Vec<Connection>,

    /// Exposed input ports when this document is used as a development.
    #[serde(default)]
    pub inputs: Vec<DevelopmentInput>,

    /// Exposed output ports when this document is used as a development.
    #[serde(default)]
    pub outputs: Vec<DevelopmentOutput>,

    /// Exposed runtime controls when this document is used as a development.
    #[serde(default)]
    pub controls: Vec<DevelopmentControl>,

    /// Where the invention's own modules sit on the canvas that shows its
    /// graph; presentation only (see [`super::layout`]). Omitted when no
    /// module is placed, so a document without one saves as it always has.
    #[serde(default, skip_serializing_if = "super::layout::Layout::is_empty")]
    pub layout: super::layout::Layout,

    /// The id of the clock that leads where a surface shows one (the status
    /// summary lists it first); presentation only (see
    /// [`Invention::summary_clocks`]). Omitted when unset: the first clock
    /// leads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_clock: Option<String>,

    /// The controls the piece asks a surface to show, in order, each with
    /// an optional label, which are presentation only, and an optional
    /// range the piece holds it within (see [`super::shown_controls`]).
    /// Omitted when empty, so a document
    /// without one saves as it always has.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shown_controls: Vec<super::shown_controls::ShownControl>,

    /// The ways the piece offers to go ("Calmer"), in order, each in words
    /// and, when it has changes, as a control that fires once (see
    /// [`super::directions`]). Omitted when empty, so a document without
    /// one saves as it always has.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub directions: Vec<super::directions::Direction>,

    /// The picture the piece asks a surface to show while it plays, an
    /// object the surface reads and the engine only keeps; presentation only
    /// (see [`super::picture`]). Omitted when unset, so a document without
    /// one saves as it always has.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::picture::deserialize"
    )]
    #[cfg_attr(feature = "rpc-schema", schemars(with = "super::picture::Picture"))]
    pub picture: Option<super::picture::Picture>,

    /// Source file path used for resolving relative development imports.
    #[serde(skip)]
    pub source_path: Option<PathBuf>,
}

fn default_version() -> String {
    parsed::ACCEPTED_VERSION.to_string()
}

impl Invention {
    /// Parses an invention from a JSON string. A refusal names the path of
    /// the field it is about (`modules[0].id`).
    pub fn from_json(json: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let mut invention = parsed::invention(json)?;
        invention.source_path = None;
        Ok(invention)
    }

    /// Loads an invention from a document file: JSON, or JSON gzipped, told
    /// apart by content and held to the 16 MiB document limit (see
    /// [`super::file`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_file(path: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let file = Path::new(path);
        let bytes = crate::pkg::read_limit::read_document(file)?;
        // A document in a package a frozen session's lockfile locks loads
        // only as verified, by the bytes on disk, before they are decoded.
        crate::pkg::lock::check_bytes(file, &bytes)?;
        let text = super::file::text(file, super::file::decode(file, &bytes)?.into_owned())?;
        let mut invention = Self::from_json(&text)?;
        invention.source_path = Some(Path::new(path).to_path_buf());
        Ok(invention)
    }

    /// Loads an invention from a JSON file.
    #[cfg(target_arch = "wasm32")]
    pub fn from_file(path: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let json = std::fs::read_to_string(path)?;
        let mut invention = Self::from_json(&json)?;
        invention.source_path = Some(Path::new(path).to_path_buf());
        Ok(invention)
    }

    /// The document's own fields (its assets, layout, development ports and
    /// controls, and source path among them) without its modules,
    /// connections and developments, which are not copied.
    pub(crate) fn without_modules(&self) -> Invention {
        // Field by field, so a field added to the document is a choice here.
        let Invention {
            version,
            minimum_core_version,
            title,
            description,
            keywords,
            developments: _,
            assets,
            modules: _,
            connections: _,
            inputs,
            outputs,
            controls,
            layout,
            main_clock,
            shown_controls,
            directions,
            picture,
            source_path,
        } = self;
        Invention {
            version: version.clone(),
            minimum_core_version: *minimum_core_version,
            title: title.clone(),
            description: description.clone(),
            keywords: keywords.clone(),
            developments: Vec::new(),
            assets: assets.clone(),
            modules: Vec::new(),
            connections: Vec::new(),
            inputs: inputs.clone(),
            outputs: outputs.clone(),
            controls: controls.clone(),
            layout: layout.clone(),
            main_clock: main_clock.clone(),
            shown_controls: shown_controls.clone(),
            directions: directions.clone(),
            picture: picture.clone(),
            source_path: source_path.clone(),
        }
    }

    /// Serializes the invention to a JSON string.
    pub fn to_json(&self) -> Result<String, Box<dyn std::error::Error>> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    /// Whether the document exposes anything to a piece that would use it as
    /// a development: an input, an output or a control.
    pub fn is_development(&self) -> bool {
        !self.inputs.is_empty() || !self.outputs.is_empty() || !self.controls.is_empty()
    }
}

/// A named development registered for use as a module type within an invention.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct DevelopmentSpec {
    /// Module type name used when instantiating this development.
    pub name: String,

    /// Optional JSON file path to a development document.
    #[serde(default)]
    pub path: Option<String>,

    /// Exact daemon-resolvable catalog reference, exclusive with path/definition.
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<crate::pkg::content::ContentRef>,

    /// Optional inline development definition.
    #[serde(default)]
    pub definition: Option<Box<Invention>>,
}

/// A shared file that module configuration can refer to: its parsed content
/// for a `.json` file, its text for any other (a script, a prompt).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct AssetSpec {
    /// The file's path. Relative paths resolve from the loading invention file.
    pub path: String,
}

/// Maps an exposed development input to an internal module input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct DevelopmentInput {
    /// The input's port name on an instance of the development.
    pub name: String,
    /// The id of the inner module it feeds.
    pub to: String,
    /// The input port it feeds on that module.
    pub to_port: String,
}

/// Maps an exposed development output to an internal module output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct DevelopmentOutput {
    /// The output's port name on an instance of the development.
    pub name: String,
    /// The id of the inner module it comes from.
    pub from: String,
    /// The output port it comes from on that module.
    pub from_port: String,
}

/// Maps an exposed development control to an internal module control.
///
/// Like the exposed inputs and outputs, an exposed control is called by its
/// `name`; listing one name more than once fans it out to every target.
///
/// A range the document wrote without one of its bounds reads with NaN there,
/// for the loader to refuse by the development's name.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct DevelopmentControl {
    /// The control's key on an instance of the development.
    pub name: String,
    /// The id of the inner module it reaches.
    pub module: String,
    /// The key of the control it reaches on that module.
    pub control: String,
    /// Narrows the range of the number control it reaches: the exposed
    /// control reports it, and holds its starting value and every write
    /// within it. It must lie within the inner control's own range. One
    /// entry of a fanned-out name may declare it for the name; several
    /// must agree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<ControlRange>,
    /// Where the name's `range` lands in the inner control, in its units:
    /// a write is mapped ends to ends, `min` to `min` and `max` to `max`
    /// (`min` above `max` runs the other way), linearly unless `scale` says
    /// `log`. The name must declare a `range`; an entry without one
    /// receives the exposed value unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_range: Option<ControlRange>,
    /// What the name is, listed in place of its first target's description.
    /// Any entry of a fanned-out name may declare it; several must agree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The unit the name's value is in, listed in place of its first
    /// target's. Any entry may declare it; several must agree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// `linear` or `log`. On an entry with a `target_range`, how that
    /// entry's map runs (`log`: equal travel gives equal ratios); on one
    /// without, the name's display scale. Kept as written so the loader
    /// refuses any other word by the development's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<String>,
}

/// A number control's range, from `min` to `max`, kept as written so a
/// saved document holds the numbers its author wrote (controls hold `f32`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ControlRange {
    /// The lower limit, in the control's units. In a `target_range`, where
    /// the `range`'s `min` lands, which may be above `max`.
    pub min: f64,
    /// The upper limit, in the control's units, or where the `range`'s `max`
    /// lands.
    pub max: f64,
}

/// Specification for a single module in an invention.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ModuleSpec {
    /// Unique identifier for this module instance.
    pub id: String,

    /// Type of module (e.g., "clock", "melody", "oscillator", "adsr", "vca", "dac").
    #[serde(rename = "type")]
    pub module_type: String,

    /// What the piece calls this module ("Lead filter"), for surfaces and
    /// agents to show beside or instead of its id; presentation only (see
    /// [`super::names`]). Omitted when unnamed, so a document without names
    /// saves as it always has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,

    /// Module-specific configuration as generic JSON.
    ///
    /// Each module factory knows how to parse its own configuration.
    /// This allows modules to define their own config structure without
    /// requiring changes to the invention format.
    ///
    /// Two config keys have format-level meaning: values containing
    /// `{ "$asset": ... }` objects are expanded from the document's declared
    /// [`assets`](Invention::assets), and a top-level `asset` key — or an
    /// `asset` key inside each entry of a top-level `samples` or `zones`
    /// array (multi-sample modules like `sample_kit` and
    /// `sample_instrument`) — is an audio asset
    /// reference ([`crate::pkg::AudioAssetRef`]): a package ref like
    /// `"fugue.drums.808@1.2.0:kick/long.wav"` or a local path object like
    /// `{ "path": "./loops/melody.wav" }`, resolved to a concrete file path
    /// before the module is built (package cache → relative to the invention
    /// file → absolute).
    #[serde(default)]
    pub config: serde_json::Value,
}

/// Time signature specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct TimeSignature {
    /// Number of beats per measure (numerator).
    pub beats_per_measure: u32,
    /// Note value that gets one beat (denominator).
    pub beat_unit: u32,
}

impl Default for TimeSignature {
    fn default() -> Self {
        Self {
            beats_per_measure: 4,
            beat_unit: 4,
        }
    }
}

/// A connection between two modules in an invention.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct Connection {
    /// Source module ID.
    pub from: String,

    /// Destination module ID.
    pub to: String,

    /// Output port name on the source module.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_port: Option<String>,

    /// Input port name on the destination module.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_port: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_basic_invention() {
        let json = r#"
        {
            "version": "1.0.0",
            "title": "Test Invention",
            "modules": [
                {
                    "id": "clock1",
                    "type": "clock",
                    "config": {
                        "bpm": 120.0
                    }
                }
            ],
            "connections": []
        }
        "#;

        let invention = Invention::from_json(json).unwrap();
        assert_eq!(invention.version, "1.0.0");
        assert_eq!(invention.title, Some("Test Invention".to_string()));
        assert_eq!(invention.modules.len(), 1);
        assert_eq!(invention.modules[0].id, "clock1");
        assert_eq!(invention.modules[0].module_type, "clock");
        assert!(invention.developments.is_empty());
        assert!(invention.assets.is_empty());
        assert!(invention.inputs.is_empty());
        assert!(invention.outputs.is_empty());
        assert!(invention.controls.is_empty());

        // Config is now generic JSON
        assert_eq!(invention.modules[0].config["bpm"], 120.0);
    }

    #[test]
    fn test_parse_invention_with_empty_config() {
        let json = r#"
        {
            "modules": [
                {
                    "id": "vca1",
                    "type": "vca"
                }
            ],
            "connections": []
        }
        "#;

        let invention = Invention::from_json(json).unwrap();
        assert_eq!(invention.modules[0].id, "vca1");
        assert!(invention.modules[0].config.is_null());
    }

    #[test]
    fn test_parse_development_document() {
        let json = r#"
        {
            "modules": [
                { "id": "osc", "type": "oscillator" }
            ],
            "connections": [],
            "inputs": [
                { "name": "frequency", "to": "osc", "to_port": "frequency" }
            ],
            "outputs": [
                { "name": "audio", "from": "osc", "from_port": "audio" }
            ],
            "controls": [
                { "name": "waveform", "module": "osc", "control": "waveform" }
            ]
        }
        "#;

        let invention = Invention::from_json(json).unwrap();
        assert!(invention.is_development());
        assert_eq!(invention.inputs[0].name, "frequency");
        assert_eq!(invention.outputs[0].name, "audio");
        assert_eq!(invention.controls[0].name, "waveform");
    }
}

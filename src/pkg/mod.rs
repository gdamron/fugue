//! `fugue.pkg.json` manifest schema and validation.
//!
//! See `src/pkg/README.md` for the field-by-field schema and per-kind
//! example manifests, and `src/pkg/SAMPLE_PACK.md` for the `sample-pack`
//! entry (`samples.json`) schema. This module is consumed by the daemon,
//! CLI, and MCP server so they all read the same structs.

#[cfg(not(target_arch = "wasm32"))]
pub mod agent_entry;
#[cfg(not(target_arch = "wasm32"))]
pub mod agent_resolve;
pub mod audio_asset;
pub mod content;
#[cfg(not(target_arch = "wasm32"))]
mod installed;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod layout;
pub mod lock;
pub mod manifest;
#[cfg(not(target_arch = "wasm32"))]
pub mod package_file;
#[cfg(not(target_arch = "wasm32"))]
pub mod policy_entry;
pub mod read_limit;
pub mod resolve;
pub mod sample_pack;
#[cfg(not(target_arch = "wasm32"))]
pub mod skill_entry;
#[cfg(not(target_arch = "wasm32"))]
mod skill_frontmatter;
pub mod validate;

pub use audio_asset::{AudioAssetRef, PackageAudioRef};
pub use lock::{LockError, LockSource, LockedPackage, Lockfile, LOCKFILE_NAME, LOCKFILE_VERSION};
pub use manifest::{
    Author, Capability, DepRef, EntrySpec, PackageKind, PackageManifest, Requires, Signing, Target,
};
pub use resolve::{
    dependency_edges, locked_edges, resolve_package, resolve_transitive, select_version,
    PackageProvider, Resolved,
};
pub use sample_pack::{
    parse_str as parse_sample_pack_str, validate as validate_sample_pack, SampleFile,
    SamplePackError, SamplePackManifest, SamplePackValidationError, SampleSlice,
};
pub use validate::{parse_str, validate, ManifestError, ValidationError};

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use audio_asset::select_package_asset;
#[cfg(not(target_arch = "wasm32"))]
pub use audio_asset::{default_packages_dir, resolve_package_asset, ResolvedPackageAsset};

#[cfg(not(target_arch = "wasm32"))]
pub use agent_entry::{check_agent_package, AgentDefinition, AgentPackageError};
#[cfg(not(target_arch = "wasm32"))]
pub use agent_resolve::{
    resolve_agent, resolve_agent_package, AgentResolveError, PromptPart, PromptSource,
    ResolvedAgent,
};
#[cfg(not(target_arch = "wasm32"))]
pub use layout::is_source_checkout;
#[cfg(not(target_arch = "wasm32"))]
pub use lock::{compute_file_hashes, compute_integrity};
#[cfg(not(target_arch = "wasm32"))]
pub use package_file::PackageFileError;
#[cfg(not(target_arch = "wasm32"))]
pub use policy_entry::{check_policy_entry, PolicyEntryError};
#[cfg(not(target_arch = "wasm32"))]
pub use skill_entry::{
    check_skill_package, is_host_safe_name, SkillCheck, SkillPackageError, SkillWarning,
};

#[cfg(not(target_arch = "wasm32"))]
pub use sample_pack::parse_path as parse_sample_pack_path;

#[cfg(not(target_arch = "wasm32"))]
pub use validate::parse_path;

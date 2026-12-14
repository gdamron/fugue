//! `fugue.pkg.json` manifest types.
//!
//! The manifest is the shared declarative format used by every (β) Fugue
//! extension kind. The struct is intentionally permissive on parse and
//! strict on [`crate::pkg::validate()`] — round-tripping unknown reserved
//! fields (`signing`) is supported so Phase 2 trust work is non-breaking.

use serde::{Deserialize, Serialize};

/// A `fugue.pkg.json` manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct PackageManifest {
    /// Reverse-DNS identifier (e.g. `fugue.example.reverb`).
    pub id: String,

    /// Package semver.
    pub version: String,

    /// What kind of extension this manifest describes.
    pub kind: PackageKind,

    /// SPDX license identifier.
    pub license: String,

    /// The credit the license asks to be shown with the content, as one
    /// line (`"Salamander Grand Piano V3 by Alexander Holm"`). Listings and
    /// pages that play the package show it beside the license.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<String>,

    /// Manifest authors. At least one required.
    #[serde(default)]
    pub authors: Vec<Author>,

    /// Short human-readable description.
    #[serde(default)]
    pub description: Option<String>,

    /// Everyday words the package is found by, at most
    /// [`crate::invention::keywords::MAX_KEYWORDS`]. A development or
    /// invention package declares its keywords in its entry document
    /// instead. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,

    /// Project / docs URL.
    #[serde(default)]
    pub homepage: Option<String>,

    /// Surfaces this package supports running in. At least one required.
    #[serde(default)]
    pub targets: Vec<Target>,

    /// Declared runtime requirements.
    #[serde(default)]
    pub requires: Requires,

    /// Other Fugue packages this manifest depends on (`id@req` strings).
    #[serde(default)]
    pub deps: Vec<String>,

    /// Policy packages this skill or agent requires (`id@req` strings).
    /// Allowed only on `skill` and `agent` packages; resolved and locked like
    /// `deps`, but each must resolve to a `policy` package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policies: Option<Vec<String>>,

    /// Skill packages this agent composes (`id@req` strings). Allowed only on
    /// `agent` packages; resolved and locked like `deps`, but each must
    /// resolve to a `skill` package that targets `in-graph-agent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<String>>,

    /// Example invention or development documents in a skill package, as
    /// paths relative to the package root. Allowed only on `skill` packages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub examples: Option<Vec<String>>,

    /// Kind-specific entry point.
    pub entry: EntrySpec,

    /// Reserved signing metadata. Phase 1 accepts but does not enforce.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing: Option<Signing>,
}

/// Extension kind discriminator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum PackageKind {
    Module,
    Development,
    Invention,
    Skill,
    Agent,
    SamplePack,
    // One Markdown file of shared rules that skills and agents require. (Kept
    // out of the doc comments, which would describe this one variant in the
    // RPC schema and turn the kind enum into a longer `oneOf`.)
    Policy,
}

impl PackageKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PackageKind::Module => "module",
            PackageKind::Development => "development",
            PackageKind::Invention => "invention",
            PackageKind::Skill => "skill",
            PackageKind::Agent => "agent",
            PackageKind::SamplePack => "sample-pack",
            PackageKind::Policy => "policy",
        }
    }

    /// Whether a package of this kind may declare `policies`.
    pub fn accepts_policies(self) -> bool {
        matches!(self, PackageKind::Skill | PackageKind::Agent)
    }

    /// Whether a package of this kind may declare `skills`.
    pub fn accepts_skills(self) -> bool {
        self == PackageKind::Agent
    }
}

/// One manifest author.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct Author {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Surface the package can be loaded into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum Target {
    ExternalAgent,
    InGraphAgent,
}

/// Declared runtime requirements.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct Requires {
    /// MCP tool ids this package expects to be available.
    #[serde(default, rename = "mcp-tools", skip_serializing_if = "Vec::is_empty")]
    pub mcp_tools: Vec<String>,

    /// Capability strings (see [`Capability`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}

/// Kind-specific entry point. The active variant must match
/// [`PackageManifest::kind`]; that invariant is enforced by validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum EntrySpec {
    Module { wasm: String },
    Invention { invention: String },
    Development { development: String },
    Skill { skill: String },
    Agent { definition: String },
    SamplePack { samples: String },
    Policy { policy: String },
}

impl EntrySpec {
    /// The kind this entry variant corresponds to.
    pub fn kind(&self) -> PackageKind {
        match self {
            EntrySpec::Module { .. } => PackageKind::Module,
            EntrySpec::Invention { .. } => PackageKind::Invention,
            EntrySpec::Development { .. } => PackageKind::Development,
            EntrySpec::Skill { .. } => PackageKind::Skill,
            EntrySpec::Agent { .. } => PackageKind::Agent,
            EntrySpec::SamplePack { .. } => PackageKind::SamplePack,
            EntrySpec::Policy { .. } => PackageKind::Policy,
        }
    }

    /// The entry path, relative to the package root.
    pub fn path(&self) -> &str {
        match self {
            EntrySpec::Module { wasm } => wasm,
            EntrySpec::Invention { invention } => invention,
            EntrySpec::Development { development } => development,
            EntrySpec::Skill { skill } => skill,
            EntrySpec::Agent { definition } => definition,
            EntrySpec::SamplePack { samples } => samples,
            EntrySpec::Policy { policy } => policy,
        }
    }
}

impl PackageManifest {
    /// The declared policy requirements, empty when the field is absent.
    pub fn policy_requirements(&self) -> &[String] {
        self.policies.as_deref().unwrap_or_default()
    }

    /// The declared skill requirements, empty when the field is absent.
    pub fn skill_requirements(&self) -> &[String] {
        self.skills.as_deref().unwrap_or_default()
    }
}

/// Reserved signing block. Phase 1 accepts but does not verify.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct Signing {
    pub key: String,
    pub signature: String,
}

/// Parsed shape of a capability string.
///
/// Capabilities are declared as flat strings in the manifest so they remain
/// forward-compatible; this enum is the parsed form returned by
/// [`Capability::parse`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Capability {
    Random,
    Time,
    FsRead(String),
    FsWrite(String),
    Net(String),
}

impl Capability {
    /// Parse a capability string. Returns `None` if the prefix is unknown
    /// or the body is empty for a scoped capability.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "random" => Some(Capability::Random),
            "time" => Some(Capability::Time),
            _ => {
                let (prefix, rest) = raw.split_once(':')?;
                match prefix {
                    "fs" => {
                        let (op, scope) = rest.split_once(':')?;
                        if scope.is_empty() {
                            return None;
                        }
                        match op {
                            "read" => Some(Capability::FsRead(scope.to_string())),
                            "write" => Some(Capability::FsWrite(scope.to_string())),
                            _ => None,
                        }
                    }
                    "net" => {
                        if rest.is_empty() {
                            None
                        } else {
                            Some(Capability::Net(rest.to_string()))
                        }
                    }
                    _ => None,
                }
            }
        }
    }
}

/// Parsed dependency reference (`id@requirement`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepRef {
    pub id: String,
    pub requirement: String,
}

impl DepRef {
    /// Parse a dep string of the form `id@requirement`. Both halves must be
    /// non-empty; the requirement is not parsed further here (the resolver
    /// ticket owns that).
    pub fn parse(raw: &str) -> Option<Self> {
        let (id, req) = raw.split_once('@')?;
        if id.is_empty() || req.is_empty() {
            return None;
        }
        Some(DepRef {
            id: id.to_string(),
            requirement: req.to_string(),
        })
    }
}

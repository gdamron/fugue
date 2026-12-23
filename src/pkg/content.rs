//! Stable, bounded discovery and references for daemon-local musical content.

use serde::{Deserialize, Serialize};

/// A portable exact package coordinate or a revision of daemon workspace content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(untagged, deny_unknown_fields)]
pub enum ContentRef {
    /// An exact installed package version; never a SemVer requirement.
    Package { package: String, version: String },
    /// A file and dependency-closure revision relative to the daemon workspace.
    Workspace {
        workspace_path: String,
        revision: String,
    },
}

/// Available musical content classification, independent of registered types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ContentKind {
    Development,
    Invention,
}

/// Delivery provenance; it never changes package identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ContentSource {
    Bundled,
    Installed,
    Workspace,
}

/// Compact catalog entry whose reference can be copied into an import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ContentEntry {
    pub id: String,
    /// The package version, or the revision of a workspace file.
    pub version: String,
    pub kind: ContentKind,
    pub name: String,
    pub summary: String,
    /// The keywords the entry document declares; absent when it declares
    /// none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    pub source: ContentSource,
    #[serde(rename = "ref")]
    pub reference: ContentRef,
}

/// A bounded request against a single catalog snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ContentListQuery {
    pub schema_version: u32,
    pub kind: Option<ContentKind>,
    pub source: Option<ContentSource>,
    pub id: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: usize,
    /// A page's `next_cursor`; it expires when the catalog changes.
    pub cursor: Option<String>,
}
fn default_limit() -> usize {
    20
}
impl Default for ContentListQuery {
    fn default() -> Self {
        Self {
            schema_version: 1,
            kind: None,
            source: None,
            id: None,
            limit: 20,
            cursor: None,
        }
    }
}

/// Inspect an exact reference without loading it into the running graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ContentDetailQuery {
    pub schema_version: u32,
    #[serde(rename = "ref")]
    pub reference: ContentRef,
}

/// Recoverable content error, shared by tools, imports and diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ContentError {
    /// A `snake_case` name for the cause, to act on.
    pub code: String,
    pub message: String,
}
impl ContentError {
    // Its only caller reads the local filesystem, which wasm32 lacks.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn new(code: &str, message: impl ToString) -> Self {
        Self {
            code: code.into(),
            message: message.to_string(),
        }
    }
}
impl std::fmt::Display for ContentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for ContentError {}

/// A page of entries and bounded diagnostics from the same generation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ContentPage {
    pub schema_version: u32,
    /// Names the catalog as it was read: it changes when anything listed does.
    pub generation: String,
    pub items: Vec<ContentEntry>,
    /// Pass as the next query's `cursor`; absent on the last page.
    pub next_cursor: Option<String>,
    /// Content that was found but cannot be used, and why.
    pub diagnostics: Vec<ContentError>,
    /// Whether more diagnostics were found than are listed.
    pub diagnostics_truncated: bool,
}

/// Authored interface, preserving alias targets and fan-out declarations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ContentInterface {
    pub inputs: Vec<crate::invention::format::DevelopmentInput>,
    pub outputs: Vec<crate::invention::format::DevelopmentOutput>,
    pub controls: Vec<crate::invention::format::DevelopmentControl>,
}

/// Bounded details; the internal module graph is deliberately omitted, so a
/// catalog listing stays small. A loaded piece's development, whether
/// declared inline, by path or by reference, is read whole with
/// [`crate::RpcCommand::GetDevelopment`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ContentDetail {
    pub schema_version: u32,
    pub generation: String,
    pub entry: ContentEntry,
    pub interface: Option<ContentInterface>,
    /// For a development, what each control it exposes lists, in the shape
    /// [`crate::ModuleDescription`] lists a module's controls: its exposed
    /// name as `key`, a description, its default, and its `kind` with the
    /// range (the narrower one where the development declares one) and
    /// unit. A name that reaches several controls lists the first; one
    /// whose control cannot be read without loading the development is
    /// left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<crate::ControlMeta>,
    pub dependencies: Vec<ContentRef>,
    pub assets: Vec<String>,
}

#[cfg(not(target_arch = "wasm32"))]
mod local;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use local::{directory, package_read_guard, read_receipt};
#[cfg(not(target_arch = "wasm32"))]
pub use local::{receipt_path, ContentCatalog, ContentReceipt, ContentRoots};

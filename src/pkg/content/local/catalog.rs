//! Session snapshots, deterministic paging and bounded development detail.

use super::*;

/// Refreshes from disk before every read, detecting external installs without
/// watchers. Digests of unchanged files come from the verification cache.
pub struct ContentCatalog {
    roots: ContentRoots,
    session: String,
    generation: String,
    sequence: u64,
    fingerprint: String,
    entries: Vec<ContentEntry>,
    diagnostics: Vec<ContentError>,
    diagnostics_truncated: bool,
    /// Packages the host makes available on demand ([`Self::set_on_demand`]).
    on_demand: std::sync::Arc<closure::OnDemand>,
}
impl ContentCatalog {
    /// Create an empty session-local catalog. No indexing runs on the audio thread.
    pub fn new(roots: ContentRoots, session: impl Into<String>) -> Self {
        Self {
            roots,
            session: session.into(),
            generation: String::new(),
            sequence: 0,
            fingerprint: String::new(),
            entries: Vec::new(),
            diagnostics: Vec::new(),
            diagnostics_truncated: false,
            on_demand: Default::default(),
        }
    }

    /// Packages, as (id, exact version), that the host makes available on
    /// demand. An entry whose only missing dependencies are among them is
    /// listed and described as if they were installed; any other missing
    /// dependency is a diagnostic as before. Loading still needs every
    /// dependency installed, so the host installs one before it loads.
    pub fn set_on_demand(&mut self, packages: impl IntoIterator<Item = (String, String)>) {
        self.on_demand = std::sync::Arc::new(packages.into_iter().collect());
    }

    fn refresh(&mut self) -> Result<()> {
        let _guard = package_read_guard(&self.roots.packages)?;
        let mut refs = Vec::new();
        let mut source_errors = Vec::new();
        for id in directory(&self.roots.packages)? {
            if !id.file_type().map_err(io_error)?.is_dir() {
                continue;
            }
            let name = id.file_name().to_string_lossy().into_owned();
            // A source checkout lists its manifest version; inspecting it
            // applies the layout rules (a mixed one is a diagnostic).
            let manifest = id.path().join("fugue.pkg.json");
            if manifest.is_file() {
                match contained(&id.path(), &manifest)
                    .and_then(|m| pkg::parse_path(m).map_err(|e| err("invalid_content", e)))
                {
                    Ok(m) if is_content(m.kind) => refs.push(ContentRef::Package {
                        package: name.clone(),
                        version: m.version,
                    }),
                    Ok(_) => {}
                    Err(e) => source_errors.push(err(
                        "invalid_content",
                        truncate(
                            &format!(
                                "invalid source checkout {}: {}",
                                manifest.display(),
                                e.message
                            ),
                            512,
                        ),
                    )),
                }
            }
            for version in directory(&id.path())? {
                if !version.file_type().map_err(io_error)?.is_dir() {
                    continue;
                }
                let version_name = version.file_name().to_string_lossy().into_owned();
                if semver::Version::parse(&version_name).is_err() {
                    continue;
                }
                let path = version.path().join("fugue.pkg.json");
                if let Ok(m) = contained(&version.path(), &path)
                    .and_then(|path| pkg::parse_path(&path).map_err(|e| err("invalid_content", e)))
                {
                    if !is_content(m.kind) {
                        continue;
                    }
                }
                refs.push(ContentRef::Package {
                    package: name.clone(),
                    version: version_name,
                });
            }
        }
        workspace_refs(&self.roots.workspace, &self.roots.workspace, &mut refs, 0)?;
        if refs.len() > MAX_FILES {
            return Err(err(
                "catalog_unavailable",
                "Catalog exceeds 10000 candidates",
            ));
        }
        let mut entries = Vec::new();
        let mut diagnostics_truncated = source_errors.len() > 20;
        let mut diagnostics: Vec<_> = source_errors.into_iter().take(20).collect();
        let mut fingerprints = BTreeMap::new();
        for reference in refs {
            match self
                .roots
                .browse(&reference, Hashing::Cached, self.on_demand.clone())
            {
                Ok(resolved) => {
                    fingerprints.extend(resolved.fingerprints);
                    entries.push(resolved.entry);
                }
                Err(mut error) => {
                    if diagnostics.len() < 20 {
                        // Name the entry: errors from a shared dependency
                        // otherwise read the same for every entry using it.
                        error.message =
                            truncate(&format!("{}: {}", label(&reference), error.message), 512);
                        diagnostics.push(error);
                    } else {
                        diagnostics_truncated = true;
                    }
                }
            }
        }
        entries.sort_by(|a, b| {
            a.id.cmp(&b.id).then_with(|| {
                match (
                    semver::Version::parse(&a.version),
                    semver::Version::parse(&b.version),
                ) {
                    (Ok(a), Ok(b)) => a.cmp(&b),
                    _ => a.version.cmp(&b.version),
                }
            })
        });
        let fingerprint = hash(
            &serde_json::to_vec(&(&entries, &diagnostics, diagnostics_truncated, fingerprints))
                .map_err(|e| err("catalog_unavailable", e))?,
        );
        if fingerprint != self.fingerprint {
            self.sequence += 1;
            self.generation = format!("{}:{}", self.session, self.sequence);
            self.fingerprint = fingerprint;
        }
        self.entries = entries;
        self.diagnostics = diagnostics;
        self.diagnostics_truncated = diagnostics_truncated;
        Ok(())
    }

    /// Return a bounded deterministic page. Cursors expire after any catalog change.
    pub fn list(&mut self, query: &ContentListQuery) -> Result<ContentPage> {
        if query.schema_version != 1 || !(1..=100).contains(&query.limit) {
            return Err(err(
                "invalid_request",
                "Use schema_version 1 and limit 1–100",
            ));
        }
        self.refresh()?;
        let filter = hash(&serde_json::to_vec(&(query.kind, query.source, &query.id)).unwrap());
        let prefix = format!("{}:{filter}:", self.generation);
        let offset = match &query.cursor {
            None => 0,
            Some(cursor) => cursor
                .strip_prefix(&prefix)
                .and_then(|s| s.parse::<usize>().ok())
                .ok_or_else(|| err("stale_cursor", "Restart list without a cursor"))?,
        };
        let entries: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| {
                query.kind.is_none_or(|k| entry.kind == k)
                    && query.source.is_none_or(|s| entry.source == s)
                    && query.id.as_ref().is_none_or(|id| entry.id == *id)
            })
            .collect();
        if offset > entries.len() {
            return Err(err("stale_cursor", "Restart list without a cursor"));
        }
        let mut page = ContentPage {
            schema_version: 1,
            generation: self.generation.clone(),
            items: Vec::new(),
            next_cursor: None,
            diagnostics: self.diagnostics.clone(),
            diagnostics_truncated: self.diagnostics_truncated,
        };
        for (index, entry) in entries.iter().enumerate().skip(offset).take(query.limit) {
            page.items.push((*entry).clone());
            page.next_cursor =
                (index + 1 < entries.len()).then(|| format!("{prefix}{}", index + 1));
            if serde_json::to_vec(&page).unwrap().len() > LIST_BYTES {
                page.items.pop();
                if page.items.is_empty() {
                    return Err(err(
                        "response_too_large",
                        "One catalog entry exceeds the list byte limit",
                    ));
                }
                page.next_cursor = Some(format!("{prefix}{index}"));
                break;
            }
        }
        Ok(page)
    }

    /// Revalidate and inspect a reference without building or playing a graph.
    pub fn detail(&mut self, query: &ContentDetailQuery) -> Result<ContentDetail> {
        if query.schema_version != 1 {
            return Err(err("invalid_request", "Use schema_version 1"));
        }
        validate_reference(&query.reference)?;
        self.refresh()?;
        let _guard = package_read_guard(&self.roots.packages)?;
        let resolved =
            self.roots
                .browse(&query.reference, Hashing::Cached, self.on_demand.clone())?;
        let development = resolved.document.is_development();
        // As a load would build it, at the rate an idle daemon builds at;
        // what a control lists does not depend on it.
        let controls = match development {
            true => {
                let mut described = resolved.document.clone();
                // Read as the browse above read it, whatever lock governs
                // this thread, so any installed version is described.
                pkg::lock::govern_here(None, || {
                    inline_to_describe(&self.roots, &mut described, 0, &self.on_demand)
                });
                let id = &resolved.entry.id;
                crate::invention::development::exposed_controls(id, &described, 44_100)
            }
            false => Vec::new(),
        };
        let interface = development.then_some(ContentInterface {
            inputs: resolved.document.inputs,
            outputs: resolved.document.outputs,
            controls: resolved.document.controls,
        });
        let detail = ContentDetail {
            schema_version: 1,
            generation: self.generation.clone(),
            entry: resolved.entry,
            interface,
            controls,
            dependencies: resolved.dependencies,
            assets: resolved.assets,
        };
        if serde_json::to_vec(&detail).unwrap().len() > DETAIL_BYTES {
            return Err(err("response_too_large", "Detail exceeds 256 KiB"));
        }
        Ok(detail)
    }

    /// Revalidate and prepare an exact catalog invention for playback.
    pub fn load_invention(&mut self, query: &ContentDetailQuery) -> Result<Invention> {
        if query.schema_version != 1 {
            return Err(err("invalid_request", "Use schema_version 1"));
        }
        self.refresh()?;
        self.roots.load_invention(&query.reference)
    }
}

/// How a diagnostic names the catalog entry it is about.
fn label(reference: &ContentRef) -> String {
    match reference {
        ContentRef::Package { package, version } => format!("{package}@{version}"),
        ContentRef::Workspace { workspace_path, .. } => format!("workspace {workspace_path}"),
    }
}

/// Package kinds the catalog lists: musical content, not samples or modules.
fn is_content(kind: pkg::PackageKind) -> bool {
    matches!(
        kind,
        pkg::PackageKind::Development | pkg::PackageKind::Invention
    )
}

/// Declares `document`'s nested developments inline, read as a browse reads
/// them, so what they expose can be described; a load prepares them so too
/// (`prepare_definition`). One that cannot be read stays as declared, and
/// what it exposes goes undescribed. Recordings stay unresolved: describing
/// loads none.
fn inline_to_describe(
    roots: &ContentRoots,
    document: &mut Invention,
    depth: usize,
    on_demand: &std::sync::Arc<closure::OnDemand>,
) {
    if depth > 64 {
        return;
    }
    let source = document.source_path.clone();
    let parent = source.as_deref().and_then(Path::parent);
    for development in &mut document.developments {
        let child = if let Some(reference) = &development.reference {
            let browsed = roots.browse(reference, Hashing::Cached, on_demand.clone());
            browsed.ok().map(|resolved| resolved.document)
        } else if let Some(path) = &development.path {
            let path = parent.map(|parent| parent.join(path));
            (path.as_deref().and_then(Path::to_str))
                .and_then(|path| Invention::from_file(path).ok())
        } else {
            development.definition.as_deref().cloned().map(|mut child| {
                child.source_path = source.clone();
                child
            })
        };
        let Some(mut child) = child else {
            continue;
        };
        inline_to_describe(roots, &mut child, depth + 1, on_demand);
        development.path = None;
        development.reference = None;
        development.definition = Some(Box::new(child));
    }
    // Config a JSON asset supplies, as a load reads it.
    let _ = crate::invention::builder::resolve_json_assets(document);
}

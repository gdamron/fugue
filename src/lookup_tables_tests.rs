use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use syn::visit::{self, Visit};

use super::*;

/// Tables built (not provided) in this process, any table.
static BUILDS: AtomicUsize = AtomicUsize::new(0);

pub(super) fn count_build() {
    BUILDS.fetch_add(1, Ordering::SeqCst);
}

/// Tables built (not provided) in this process so far.
pub(super) fn builds() -> usize {
    BUILDS.load(Ordering::SeqCst)
}

#[test]
fn every_table_given_its_parts_holds_exactly_what_it_builds() {
    for (index, table) in ALL.iter().enumerate() {
        assert!(table.provided_matches_built(), "table {index}");
    }
}

#[test]
fn the_parts_end_to_end_are_the_values_provide_takes() {
    let parts: Vec<Vec<f32>> = (0..part_count()).map(|i| part(i).unwrap()).collect();
    assert!(part(part_count()).is_none());
    let values = parts.concat();
    assert_eq!(values.len(), value_count());
    // Built tables keep what they hold, which is what these values are.
    provide(values).unwrap();
    // A wave of the wavetables is its own part, as the drive's shapes are:
    // no part is a large piece of work.
    assert!(part_count() > 256, "{}", part_count());
}

#[test]
fn provide_refuses_values_that_are_not_every_tables() {
    let error = provide(vec![0.0; 3]).unwrap_err();
    assert_eq!(
        error,
        ProvideError {
            given: 3,
            expected: value_count()
        }
    );
    assert!(error.to_string().contains("not 3"), "{error}");
}

/// `provide` hands the first table the values it was given: the largest,
/// so what is copied is small.
#[test]
fn the_first_table_is_the_largest_by_far() {
    let first = ALL[0].len();
    let rest: usize = ALL[1..].iter().map(|table| table.len()).sum();
    assert!(first > 50 * rest, "{first} against {rest}");
}

/// A host readies the tables so no module built later builds one: a table
/// left out of `ALL` would be built here, by the first module that reads
/// it.
#[test]
fn no_module_built_after_ready_builds_a_table() {
    ready();
    assert!(ALL.iter().all(|table| table.is_built()));
    let registry = crate::ModuleRegistry::default();
    let before = BUILDS.load(Ordering::SeqCst);
    let mut built = Vec::new();
    for type_id in registry.types() {
        if registry.is_sink(type_id) {
            // Building a sink may open a file or stream; sinks read no table.
            continue;
        }
        if registry
            .build(type_id, 48_000, &serde_json::json!({}))
            .is_ok()
        {
            built.push(type_id.to_string());
        }
    }
    assert_eq!(BUILDS.load(Ordering::SeqCst), before, "built: {built:?}");
    for reader in ["macro_oscillator", "drive", "contour", "step_sequencer"] {
        assert!(
            built.iter().any(|t| t == reader),
            "'{reader}' was not built"
        );
    }
}

/// Every non-test `.rs` file under `dir`.
fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "tests" {
                sources(&path, out);
            }
        } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
            out.push(path);
        }
    }
}

fn test_only(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("test")
            || (attr.path().is_ident("cfg")
                && attr
                    .parse_args::<syn::Path>()
                    .is_ok_and(|path| path.is_ident("test")))
    })
}

/// Lazily built statics in the modules' code that are not tables, as
/// (file under `src/`, name, what it is instead). Only what holds no values
/// computed for every module of a type belongs here.
const NOT_TABLES: &[(&str, &str, &str)] = &[(
    "modules/sample_loading/mod.rs",
    "CACHE",
    "the decoded samples loaded so far, filled as assets load on a control thread",
)];

/// The lazily built statics in one file: tables, and anything else.
#[derive(Default)]
struct Statics {
    tables: Vec<String>,
    others: Vec<String>,
}

impl<'ast> Visit<'ast> for Statics {
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if !test_only(&item.attrs) {
            visit::visit_item_mod(self, item);
        }
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if !test_only(&item.attrs) {
            visit::visit_item_fn(self, item);
        }
    }

    fn visit_item_macro(&mut self, item: &'ast syn::ItemMacro) {
        if !test_only(&item.attrs) {
            visit::visit_item_macro(self, item);
        }
    }

    fn visit_item_static(&mut self, item: &'ast syn::ItemStatic) {
        if test_only(&item.attrs) {
            return;
        }
        let name = item.ident.to_string();
        if matches!(item.mutability, syn::StaticMutability::Mut(_)) {
            // Filled in place by whoever writes it first.
            self.others.push(format!("static mut {name}"));
            return;
        }
        let syn::Type::Path(ty) = &*item.ty else {
            return;
        };
        let Some(outer) = ty.path.segments.last() else {
            return;
        };
        let outer = outer.ident.to_string();
        if outer == "Table" {
            self.tables.push(name);
        } else if ["LazyLock", "OnceLock", "OnceCell", "Lazy", "Once"].contains(&outer.as_str()) {
            self.others.push(name);
        }
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if mac.path.is_ident("thread_local") || mac.path.is_ident("lazy_static") {
            let name = mac.path.segments.last().map(|s| s.ident.to_string());
            self.others.push(format!("{}!", name.unwrap_or_default()));
        }
        visit::visit_macro(self, mac);
    }
}

/// A lazily built static in the code modules run is a [`Table`] listed in
/// [`ALL`], so [`ready`] and [`provide`] reach it. A source scan, so a new
/// one is caught the moment it is written.
#[test]
fn every_lazily_built_static_modules_read_is_a_listed_table() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    for dir in ["modules", "dsp", "music"] {
        sources(&root.join(dir), &mut files);
    }
    let mut tables = Vec::new();
    let mut others = Vec::new();
    for file in &files {
        let text = fs::read_to_string(file).unwrap();
        let parsed = syn::parse_file(&text).unwrap();
        let mut statics = Statics::default();
        statics.visit_file(&parsed);
        // Joined with '/', whatever the platform's separator.
        let at = file
            .strip_prefix(&root)
            .unwrap()
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        tables.extend(statics.tables.into_iter().map(|t| format!("{at}: {t}")));
        others.extend(
            statics
                .others
                .into_iter()
                .filter(|name| {
                    !NOT_TABLES
                        .iter()
                        .any(|(file, n, _)| *file == at && n == name)
                })
                .map(|name| format!("{at}: {name}")),
        );
    }
    assert!(
        others.is_empty(),
        "make these a lookup_tables::Table listed in ALL: {others:#?}"
    );
    assert_eq!(
        tables.len(),
        ALL.len(),
        "every Table is listed in lookup_tables::ALL: {tables:#?}"
    );
}

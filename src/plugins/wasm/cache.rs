//! Compiled components, kept on disk so a module compiles once.

use std::error::Error;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Once;

use sha2::{Digest, Sha256};
use wasmtime::component::Component;
use wasmtime::Engine;

const CACHE_VERSION: &str = "v2";

/// Names the directory that holds compiled components, in place of
/// `~/.fugue/cache/wasm`. It holds native code that runs as it loads, so only
/// the user should be able to write there.
pub const CACHE_DIR_ENV: &str = "FUGUE_WASM_CACHE_DIR";

/// `$FUGUE_WASM_CACHE_DIR` when set, otherwise `~/.fugue/cache/wasm`.
#[cfg(not(test))]
pub(super) fn dir() -> Result<PathBuf, Box<dyn Error>> {
    if let Some(dir) = std::env::var_os(CACHE_DIR_ENV) {
        return Ok(PathBuf::from(dir));
    }
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    Ok(PathBuf::from(home).join(".fugue/cache/wasm"))
}

/// A directory of the tests' own, never the user's.
#[cfg(test)]
pub(super) fn dir() -> Result<PathBuf, Box<dyn Error>> {
    Ok(super::fixture::target_dir().join("cache"))
}

/// The component at `wasm_path`, from the cache in `dir` if these bytes were
/// compiled before. A cache that cannot be written is reported once, and
/// every load then compiles.
pub(super) fn component(
    engine: &Engine,
    wasm_path: &Path,
    dir: Result<PathBuf, Box<dyn Error>>,
) -> Result<Component, Box<dyn Error>> {
    let bytes = fs::read(wasm_path)?;
    let cached = dir.map(|dir| dir.join(file_name(engine, &bytes)));
    if let Some(cached) = cached.as_ref().ok().filter(|cached| cached.exists()) {
        // SAFETY: the file must be a component wasmtime serialized, unaltered.
        // Only `write_whole` below writes files of this name, renaming each
        // into place complete, and the directory is the user's own.
        let component = unsafe { Component::deserialize_file(engine, cached) };
        // One wasmtime itself refuses is compiled again.
        if let Ok(component) = component {
            return Ok(component);
        }
    }
    let component = Component::new(engine, &bytes)?;
    if let Err(error) = cached.and_then(|cached| store(&component, &cached)) {
        static REPORT: Once = Once::new();
        REPORT.call_once(|| eprintln!("compiled wasm modules are not being cached: {error}"));
    }
    Ok(component)
}

fn store(component: &Component, cached: &Path) -> Result<(), Box<dyn Error>> {
    let cannot_write = |error| format!("cannot write '{}': {error}", cached.display());
    if let Some(dir) = cached.parent() {
        fs::create_dir_all(dir).map_err(cannot_write)?;
    }
    write_whole(cached, &component.serialize()?).map_err(cannot_write)?;
    Ok(())
}

/// Writes `path` in one step, so no reader sees part of it.
pub(super) fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let write = WRITES.fetch_add(1, Ordering::Relaxed);
    let beside = path.with_extension(format!("{}-{write}.tmp", std::process::id()));
    let written = fs::write(&beside, bytes).and_then(|()| fs::rename(&beside, path));
    if written.is_err() {
        let _ = fs::remove_file(&beside);
    }
    written
}

/// Names the compiled form of `wasm` by its bytes and what the engine compiles
/// for (wasmtime's version, its settings, the target).
fn file_name(engine: &Engine, wasm: &[u8]) -> String {
    let mut compatibility = DefaultHasher::new();
    (engine.precompile_compatibility_hash()).hash(&mut compatibility);
    let mut hasher = Sha256::new();
    hasher.update(CACHE_VERSION.as_bytes());
    hasher.update(compatibility.finish().to_le_bytes());
    hasher.update(wasm);
    format!("{}.cwasm", crate::hex::lower_hex(&hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one file in `dir`.
    fn only_file(dir: &Path) -> PathBuf {
        let mut files = fs::read_dir(dir).unwrap().map(|file| file.unwrap().path());
        let file = files.next().expect("a cached component");
        assert_eq!(files.next(), None);
        file
    }

    #[test]
    fn a_component_is_compiled_once_and_again_when_its_bytes_change() {
        let engine = super::super::component_engine().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let (wasm, dir) = (temp.path().join("guest.wasm"), temp.path().join("cache"));
        fs::write(&wasm, "(component)").unwrap();
        component(&engine, &wasm, Ok(dir.clone())).unwrap();
        let first = only_file(&dir);
        component(&engine, &wasm, Ok(dir.clone())).unwrap();
        assert_eq!(only_file(&dir), first);
        let copy = temp.path().join("copy.wasm");
        fs::copy(&wasm, &copy).unwrap();
        component(&engine, &copy, Ok(dir.clone())).unwrap();
        assert_eq!(only_file(&dir), first, "named by its bytes, not its path");

        fs::write(&wasm, "(component (component))").unwrap();
        component(&engine, &wasm, Ok(dir.clone())).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    }

    #[test]
    fn a_cached_file_wasmtime_refuses_is_replaced() {
        let engine = super::super::component_engine().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let (wasm, dir) = (temp.path().join("guest.wasm"), temp.path().join("cache"));
        fs::write(&wasm, "(component)").unwrap();
        component(&engine, &wasm, Ok(dir.clone())).unwrap();
        let cached = only_file(&dir);
        let compiled = fs::read(&cached).unwrap();
        fs::write(&cached, "junk").unwrap();
        component(&engine, &wasm, Ok(dir.clone())).unwrap();
        assert!(fs::read(only_file(&dir)).unwrap() == compiled);
    }

    #[test]
    fn a_component_loads_without_a_cache_it_can_write() {
        let engine = super::super::component_engine().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let (wasm, dir) = (temp.path().join("guest.wasm"), temp.path().join("cache"));
        fs::write(&wasm, "(component)").unwrap();
        fs::write(&dir, "a file").unwrap();
        component(&engine, &wasm, Ok(dir.clone())).unwrap();
        assert_eq!(fs::read(&dir).unwrap(), b"a file");
        component(&engine, &wasm, Err("HOME is not set".into())).unwrap();
    }
}

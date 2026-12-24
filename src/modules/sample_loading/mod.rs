//! Shared audio sample loading for sample-playback modules.
//!
//! Everything here runs off the audio thread: source resolution (package
//! refs, paths, https URLs), WAV/FLAC decode, and the process-wide buffer
//! cache. Modules keep only the resulting `Arc<SampleData>` and read it
//! allocation-free in `process()` via [`SampleData::sample_at`] /
//! [`SampleData::frame_at`], which convert a file at another rate than the
//! engine's as they read.
//!
//! The [`elastic`] submodule adds a shared WSOLA reader for independent
//! time-stretch and pitch-shift on top of the same buffers; its per-asset
//! analysis follows the same rule (computed off the audio thread on load,
//! cached once per asset alongside the buffer).

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, OnceLock};

use serde::Deserialize;

use crate::audio_thread::ControlLock;

mod asset;
mod decode;
pub(crate) mod elastic;
mod local;
mod provided;
mod store;

#[cfg(test)]
pub(crate) use asset::LOADS;
pub(crate) use asset::{AssetLoader, SAMPLE_ASSET};

#[cfg_attr(not(target_arch = "wasm32"), allow(unused_imports))]
pub(crate) use provided::in_pieces;

#[cfg(test)]
mod conversion_tests;
#[cfg(test)]
mod tests;

/// A decoded sample, read as stereo at the engine sample rate.
///
/// It holds the file's frames as recorded: at the file's own rate, a 16-bit
/// file as 16-bit integers (see [`store`]), and a mono file once, read on
/// both sides. The frames are shared: a provided file's buffers at every
/// engine rate read the one decode the provided store holds. A file at
/// another rate than the engine's is converted in each read, with the cubic
/// kernel the reads share, so positions and lengths are in engine-rate
/// frames throughout.
///
/// # Ownership
///
/// Every `Arc<SampleData>` comes from the process-wide sample cache
/// ([`load_cached_sample`]), which holds each buffer for as long as anything
/// else does. So the last drop of any other clone never frees one: an
/// audio-side clone (a voice letting go of a replaced sample) may drop on
/// the audio thread. An asset payload ([`asset`]) carries the cache's `Arc`
/// itself, and only the module's handle on it is retired.
pub(crate) struct SampleData {
    frames: Arc<store::Frames>,
    /// Length in engine-rate frames.
    len: usize,
    /// Whether the file is at the engine rate, so frames read as stored.
    native: bool,
    /// Source frames per engine-rate frame.
    ratio: f64,
    source_sample_rate: u32,
    target_sample_rate: u32,
    /// Per-asset elastic (WSOLA) analysis, computed lazily by
    /// [`Self::elastic_analysis`] and cached here so it exists once per
    /// process-cached buffer no matter how many modules read it.
    elastic: OnceLock<Arc<elastic::ElasticAnalysis>>,
}

impl SampleData {
    fn new(frames: Arc<store::Frames>, source_sample_rate: u32, target_sample_rate: u32) -> Self {
        let held = frames.len();
        let native = source_sample_rate == target_sample_rate;
        // The length a conversion of the whole file at load would have had.
        let len = if native || held == 0 {
            held
        } else {
            ((held as f64 * target_sample_rate as f64) / source_sample_rate as f64)
                .round()
                .max(1.0) as usize
        };
        Self {
            frames,
            len,
            native,
            ratio: source_sample_rate as f64 / target_sample_rate as f64,
            source_sample_rate,
            target_sample_rate,
            elastic: OnceLock::new(),
        }
    }

    /// No sample: what a player holds before its first is written.
    pub(crate) fn empty(sample_rate: u32) -> Self {
        Self::new(Arc::new(store::Frames::empty()), sample_rate, sample_rate)
    }

    /// Length in engine-rate frames.
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// Converts a frame address authored against the source file into this
    /// buffer's engine-rate frame domain.
    pub(crate) fn scaled_frame(&self, frame: u64) -> Result<usize, String> {
        let source_rate = u128::from(self.source_sample_rate.max(1));
        let target_rate = u128::from(self.target_sample_rate);
        let scaled = (u128::from(frame) * target_rate + source_rate / 2) / source_rate;
        usize::try_from(scaled).map_err(|_| format!("sample frame {} is too large", frame))
    }

    /// Reads both channels at fractional engine-rate frame position `pos`
    /// using the shared cubic interpolation kernel. Used for audio-rate
    /// pitched playback; the rate conversion is folded into the position.
    #[inline]
    pub(crate) fn sample_at(&self, pos: f64) -> (f32, f32) {
        if self.native {
            self.frames.cubic(pos)
        } else {
            self.frames.cubic_converted(pos, self.len, self.ratio)
        }
    }

    /// Reads both channels at engine-rate frame `frame`: the stored frame for
    /// a file at the engine rate, so unity-speed playback needs no kernel;
    /// otherwise the cubic read a conversion of the whole file would make.
    #[inline]
    pub(crate) fn frame_at(&self, frame: usize) -> (f32, f32) {
        if self.native {
            self.frames.frame(frame)
        } else {
            self.frames.cubic(frame as f64 * self.ratio)
        }
    }

    /// Per-asset elastic analysis, computed on first request and then shared
    /// by every reader of this buffer. Allocates: call from module build /
    /// asset load (off the audio thread), never from `process()`.
    pub(crate) fn elastic_analysis(&self) -> Arc<elastic::ElasticAnalysis> {
        Arc::clone(
            self.elastic
                .get_or_init(|| Arc::new(elastic::ElasticAnalysis::analyze(self))),
        )
    }

    /// Lock-free view of the cached analysis for the audio thread. `None`
    /// until a loader has called [`Self::elastic_analysis`].
    #[inline]
    pub(crate) fn cached_elastic_analysis(&self) -> Option<&Arc<elastic::ElasticAnalysis>> {
        self.elastic.get()
    }

    /// A decoded file, read at `target_sample_rate`.
    fn from_decoded(decoded: decode::Decoded, target_sample_rate: u32) -> Self {
        Self::new(
            Arc::new(decoded.frames),
            decoded.sample_rate,
            target_sample_rate,
        )
    }

    /// Float samples interleaved over `channels`, as a decoder would give
    /// them.
    #[cfg(test)]
    pub(crate) fn from_interleaved(
        channels: usize,
        sample_rate: u32,
        target_sample_rate: u32,
        samples: Vec<f32>,
    ) -> Self {
        let frames = samples.len().div_ceil(channels.max(1));
        let samples = samples.into_iter().map(Ok::<f32, String>);
        let split = decode::split(samples, channels, frames, frames).expect("in memory");
        Self::new(
            Arc::new(decode::float_frames(split)),
            sample_rate,
            target_sample_rate,
        )
    }
}

/// Reads the shared `mode` config key used by sample-playback modules:
/// `"classic"` (the default) keeps speed and pitch coupled; `"elastic"`
/// enables the WSOLA reader with independent `time_ratio` / `pitch_ratio`.
pub(crate) fn elastic_mode_from_config(
    module: &str,
    config: &serde_json::Value,
) -> Result<bool, String> {
    match config.get("mode") {
        None => Ok(false),
        Some(value) => match value.as_str() {
            Some("classic") => Ok(false),
            Some("elastic") => Ok(true),
            _ => Err(format!(
                "{}: 'mode' must be \"classic\" or \"elastic\"",
                module
            )),
        },
    }
}

/// Reads the shared `asset` config key. Invention loads resolve it before
/// factories run; live module additions may still supply a package ref here.
pub(crate) fn asset_from_config(config: &serde_json::Value) -> Result<Option<String>, String> {
    let read = |value| {
        asset_source(value).map_err(|err| format!("invalid asset reference {value}: {err}"))
    };
    config.get("asset").map(read).transpose()
}

/// The source an asset reference names: a package ref, a path or a URL.
pub(crate) fn asset_source(value: &serde_json::Value) -> Result<String, serde_json::Error> {
    use crate::pkg::AudioAssetRef;
    Ok(match AudioAssetRef::deserialize(value)? {
        AudioAssetRef::Text(text) => text,
        AudioAssetRef::Local { path } => path,
    })
}

/// Refuses a field of one multi-sample entry (a kit slot, an instrument
/// zone) that the entry does not take, so a retired spelling such as `gain`
/// is refused rather than silently ignored. `path` names the entry
/// (`samples[0]`).
pub(crate) fn check_entry_fields(
    entry: &serde_json::Map<String, serde_json::Value>,
    path: &str,
    fields: &[&str],
) -> Result<(), String> {
    match entry.keys().find(|key| !fields.contains(&key.as_str())) {
        Some(key) => Err(format!(
            "{path} has no field '{key}'; it takes {}",
            fields.join(", ")
        )),
        None => Ok(()),
    }
}

/// Package refs (`id@requirement:file`) resolve through the installed package
/// cache; any other string loads unchanged as a path or https URL. Note the
/// sample cache below is keyed by the resolved path, so two spellings of
/// the same sample share one buffer.
pub(crate) fn resolve_source(source: &str) -> Result<String, String> {
    let Some(reference) = crate::pkg::PackageAudioRef::parse(source) else {
        return Ok(source.to_string());
    };

    // No package cache here: a ref resolves only to a sample the host
    // provided ([`provide_package_sample`]).
    #[cfg(target_arch = "wasm32")]
    {
        provided::resolve(&reference).ok_or_else(|| provided::unresolved(&reference))
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let packages_dir = crate::pkg::default_packages_dir()?;
        let resolved = crate::pkg::resolve_package_asset(&reference, &packages_dir, None)?;
        Ok(resolved.file.to_string_lossy().into_owned())
    }
}

/// Provides the file `path` of package `id` at `version` as `bytes`, for an
/// engine with no package cache (the browser engine). It is decoded once,
/// at its own rate, into the provided store, which holds it from then on in
/// place of its bytes, and a buffer reading those frames at `sample_rate`
/// goes into the sample cache, so a load at that rate finds it. A document's
/// package refs then resolve to provided files (see [`provided`]). Returns
/// the source the file resolves to. Bytes that do not decode are refused,
/// naming the sample, and are not kept. Control thread.
#[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
pub(crate) fn provide_package_sample(
    id: &str,
    version: &str,
    path: &str,
    bytes: Vec<u8>,
    sample_rate: u32,
) -> Result<String, String> {
    crate::audio_thread::debug_assert_control_thread("providing a sample");
    let (source, new) = provided::record(id, version, path, bytes)?;
    match load_cached_sample(&source, sample_rate) {
        Ok(_) => Ok(source),
        Err(err) => {
            // A file another engine provided and decoded stays.
            if new {
                provided::withdraw(&source);
            }
            Err(format!("sample {source} did not load: {err}"))
        }
    }
}

/// Resolves, decodes and caches a sample outside the audio thread.
/// Returns the concrete source path as well so package-aware callers can load
/// metadata adjacent to the resolved asset.
pub(crate) fn load_sample_source(
    source: &str,
    target_sample_rate: u32,
) -> Result<(String, Arc<SampleData>), String> {
    let resolved = resolve_source(source)?;
    let sample = load_cached_sample(&resolved, target_sample_rate)?;
    Ok((resolved, sample))
}

/// Process-wide cache of decoded buffers, keyed by the resolved
/// source ([`resolve_source`]), so a package ref and the direct path to the
/// same installed file share one buffer, and by the engine sample rate. A
/// file inside a package's source checkout, which is edited in place, is also
/// keyed by the SHA-256 of its bytes ([`local`]), so an edit decodes afresh;
/// [`cache_loaded`] reclaims its older revisions once nothing else holds them.
type SampleKey = (String, u32, Option<String>);
type SampleCache = ControlLock<HashMap<SampleKey, Arc<SampleData>>>;

fn sample_cache() -> &'static SampleCache {
    static CACHE: OnceLock<SampleCache> = OnceLock::new();
    CACHE.get_or_init(|| ControlLock::new(HashMap::new()))
}

/// Takes the sample cache's lock, as a load does, holding it while the
/// guard lives.
#[cfg(test)]
pub(crate) fn hold_sample_cache() -> impl Sized {
    sample_cache().lock().unwrap()
}

/// Returns the buffer for `(source, target_sample_rate)`, decoding it
/// (and caching) only on a miss. A decode error leaves the cache untouched.
///
/// The cache keeps every buffer it returns (a source-checkout revision until a
/// newer one is cached and nothing else holds it), so dropping a returned
/// `Arc` (on the audio thread, say, as a voice lets go of a replaced sample)
/// never frees it.
pub(crate) fn load_cached_sample(
    source: &str,
    target_sample_rate: u32,
) -> Result<Arc<SampleData>, String> {
    // A source-checkout file, or a governed package file, is read once: its
    // digest keys the cache, and the same bytes decode on a miss, so the key
    // always names what was decoded.
    let (bytes, digest) = local::read_digested_sample(source)?.unzip();
    let key = (source.to_string(), target_sample_rate, digest);

    if let Some(cached) = sample_cache().lock().unwrap().get(&key) {
        return Ok(Arc::clone(cached));
    }

    let sample = match bytes {
        Some(bytes) => decode_sample(source, Opened::bytes(bytes), target_sample_rate)?,
        None => match provided_sample(source, target_sample_rate) {
            Some(sample) => sample?,
            None => load_sample(source, target_sample_rate)?,
        },
    };
    Ok(cache_loaded(key, Arc::new(sample)))
}

/// Caches `sample` under `key`, returning the buffer the cache keeps: one
/// another thread cached since this one missed, if any, so the cache owns
/// every buffer returned. The one decoded here is then dropped, on this
/// control thread.
///
/// Caching a new source-checkout revision of a path also reclaims older
/// revisions of that path and rate that nothing else holds. One still held
/// stays cached, so its reader's final drop never frees it on the audio
/// thread; it is reclaimed when a later load caches another revision.
fn cache_loaded(key: SampleKey, sample: Arc<SampleData>) -> Arc<SampleData> {
    let mut stale = Vec::new();
    let kept = {
        let mut cache = sample_cache().lock().unwrap();
        // Lookups clone under this lock, so a count of 1 cannot rise here.
        let unused: Vec<SampleKey> = cache
            .iter()
            .filter(|(k, held)| {
                key.2.is_some()
                    && k.2.is_some()
                    && k.0 == key.0
                    && k.1 == key.1
                    && k.2 != key.2
                    && Arc::strong_count(held) == 1
            })
            .map(|(k, _)| k.clone())
            .collect();
        stale.extend(unused.iter().filter_map(|k| cache.remove(k)));
        Arc::clone(cache.entry(key).or_insert(sample))
    };
    drop(stale);
    kept
}

/// The buffer at `target_sample_rate` for a provided file, reading the
/// frames the provided store holds; `None` when `source` names none. Only
/// the browser engine is provided samples; native loads read files.
fn provided_sample(source: &str, target_sample_rate: u32) -> Option<Result<SampleData, String>> {
    #[cfg(not(any(test, target_arch = "wasm32")))]
    {
        let _ = (source, target_sample_rate);
        None
    }
    #[cfg(any(test, target_arch = "wasm32"))]
    {
        let held = provided::held(source)?;
        let data = SampleData::new(held.frames, held.sample_rate, target_sample_rate);
        Some(checked(data, false, target_sample_rate))
    }
}

fn load_sample(source: &str, target_sample_rate: u32) -> Result<SampleData, String> {
    decode_sample(source, open_source(source)?, target_sample_rate)
}

/// An opened sample.
struct Opened {
    reader: Box<dyn Read>,
    /// Whether it was downloaded.
    remote: bool,
    /// Its length in bytes, when known before reading.
    size: Option<u64>,
}

impl Opened {
    fn bytes(bytes: impl AsRef<[u8]> + 'static) -> Self {
        Self {
            size: Some(bytes.as_ref().len() as u64),
            reader: Box::new(std::io::Cursor::new(bytes)),
            remote: false,
        }
    }
}

fn decode_sample(
    source: &str,
    Opened {
        reader,
        remote,
        size,
    }: Opened,
    target_sample_rate: u32,
) -> Result<SampleData, String> {
    let data = SampleData::from_decoded(decode::decode(source, reader, size)?, target_sample_rate);
    checked(data, remote, target_sample_rate)
}

/// Refuses a buffer with no frames, or more engine-rate frames than reads
/// can index.
fn checked(data: SampleData, remote: bool, target_sample_rate: u32) -> Result<SampleData, String> {
    if data.len() == 0 {
        let location = if remote { "URL" } else { "file" };
        return Err(format!("Decoded empty sample from {}", location));
    }
    // Reads index engine-rate frames as `isize`: a file at a very low rate
    // could otherwise claim more of them than a 32-bit target can index.
    if data.len() > isize::MAX as usize {
        return Err(format!(
            "sample is too long at {} Hz: {} frames",
            target_sample_rate,
            data.len()
        ));
    }

    Ok(data)
}

fn open_source(source: &str) -> Result<Opened, String> {
    #[cfg(target_arch = "wasm32")]
    {
        Err(format!(
            "Sample loading is not available on wasm32 except for provided package samples, \
             so '{source}' cannot load"
        ))
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        if source.starts_with("https://") {
            let response = crate::http::get(source)
                .map_err(|err| format!("Failed to download sample: {}", err))?;
            return Ok(Opened {
                reader: Box::new(response.into_body().into_reader()),
                remote: true,
                size: None,
            });
        }

        if source.starts_with("http://") {
            return Err("Only https:// URLs are supported".to_string());
        }

        // Buffered: the decoders read a few bytes at a time, and an unbuffered
        // file turns each read into a syscall.
        let file = std::fs::File::open(source)
            .map_err(|err| format!("Failed to open sample '{}': {}", source, err))?;
        let size = file.metadata().ok().map(|metadata| metadata.len());
        Ok(Opened {
            reader: Box::new(std::io::BufReader::new(file)),
            remote: false,
            size,
        })
    }
}

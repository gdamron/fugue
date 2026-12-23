//! The file a sink records to: its format, its destination, and the writer
//! that encodes frames into it.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;

use hound::{SampleFormat, WavSpec, WavWriter};

/// Bit depth used when encoding FLAC output. 24-bit preserves most of the f32
/// graph signal's dynamic range while keeping files lossless.
const FLAC_BITS_PER_SAMPLE: u32 = 24;

/// Container format for rendered audio, chosen from the output path extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    /// 32-bit float WAV, for any extension but `.flac`.
    Wav,
    /// 24-bit FLAC.
    Flac,
}

impl OutputFormat {
    pub(super) fn from_path(path: &str) -> Self {
        let ext = path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(path)
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase());
        match ext.as_deref() {
            Some("flac") => OutputFormat::Flac,
            _ => OutputFormat::Wav,
        }
    }
}

/// Where a sink records. The writer thread creates (or truncates) the file
/// only once the sink first processes audio, so a sink built and dropped
/// without playing (a document or edit being checked, or a change refused
/// after it was prepared) never touches the file, nor one already recording
/// at the same path.
pub(super) struct Destination {
    pub(super) path: PathBuf,
    pub(super) format: OutputFormat,
    pub(super) sample_rate: u32,
}

impl Destination {
    /// Refuses a destination that cannot be created, without creating or
    /// truncating it: a missing folder, a path that is a folder, or an
    /// existing file that cannot be opened for writing. A failure only
    /// creating the file shows later, through [`AudioFileSinkHandle::error`].
    ///
    /// [`AudioFileSinkHandle::error`]: super::super::AudioFileSinkHandle::error
    pub(super) fn check(&self) -> Result<(), String> {
        let refuse = |reason: &str| format!("Failed to create '{}': {reason}", self.path.display());
        let folder = match self.path.parent() {
            Some(folder) if !folder.as_os_str().is_empty() => folder,
            _ => std::path::Path::new("."),
        };
        if !folder.is_dir() {
            return Err(refuse("its folder does not exist"));
        }
        if self.path.is_dir() {
            return Err(refuse("it is a folder"));
        }
        if self.path.exists() {
            std::fs::OpenOptions::new()
                .write(true)
                .open(&self.path)
                .map_err(|err| refuse(&err.to_string()))?;
        }
        Ok(())
    }

    pub(super) fn open(&self) -> Result<FileWriter, String> {
        let file = File::create(&self.path)
            .map_err(|err| format!("Failed to create '{}': {}", self.path.display(), err))?;
        Ok(match self.format {
            OutputFormat::Wav => FileWriter::Wav(
                WavWriter::new(
                    BufWriter::new(file),
                    WavSpec {
                        channels: 2,
                        sample_rate: self.sample_rate,
                        bits_per_sample: 32,
                        sample_format: SampleFormat::Float,
                    },
                )
                .map_err(|err| format!("Failed to start '{}': {}", self.path.display(), err))?,
            ),
            OutputFormat::Flac => FileWriter::Flac {
                file: BufWriter::new(file),
                sample_rate: self.sample_rate,
                samples: Vec::new(),
            },
        })
    }
}

/// Background-thread writer for the selected output format.
pub(super) enum FileWriter {
    Wav(WavWriter<BufWriter<File>>),
    Flac {
        file: BufWriter<File>,
        sample_rate: u32,
        samples: Vec<i32>,
    },
}

impl FileWriter {
    pub(super) fn write_frame(&mut self, left: f32, right: f32) -> Result<(), ()> {
        match self {
            FileWriter::Wav(writer) => {
                writer.write_sample(left).map_err(|_| ())?;
                writer.write_sample(right).map_err(|_| ())?;
                Ok(())
            }
            FileWriter::Flac { samples, .. } => {
                samples.push(float_to_i24(left));
                samples.push(float_to_i24(right));
                Ok(())
            }
        }
    }

    pub(super) fn finalize(self) -> Result<(), String> {
        match self {
            FileWriter::Wav(writer) => writer.finalize().map_err(|err| err.to_string()),
            FileWriter::Flac {
                mut file,
                sample_rate,
                samples,
            } => encode_flac(&mut file, &samples, sample_rate),
        }
    }
}

/// Converts a normalized f32 sample to a 24-bit signed integer for FLAC.
#[inline]
fn float_to_i24(sample: f32) -> i32 {
    const SCALE: f32 = ((1_i32 << (FLAC_BITS_PER_SAMPLE - 1)) - 1) as f32;
    (sample.clamp(-1.0, 1.0) * SCALE).round() as i32
}

/// Encodes interleaved stereo 24-bit samples to FLAC and writes them to `file`.
fn encode_flac(
    file: &mut BufWriter<File>,
    samples: &[i32],
    sample_rate: u32,
) -> Result<(), String> {
    use flacenc::component::BitRepr;
    use flacenc::error::Verify;

    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|(_, err)| format!("FLAC encoder config error: {:?}", err))?;
    let source = flacenc::source::MemSource::from_samples(
        samples,
        2,
        FLAC_BITS_PER_SAMPLE as usize,
        sample_rate as usize,
    );
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
        .map_err(|err| format!("FLAC encode failed: {:?}", err))?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream
        .write(&mut sink)
        .map_err(|err| format!("FLAC serialize failed: {:?}", err))?;
    file.write_all(sink.as_slice())
        .map_err(|err| format!("Failed to write FLAC: {}", err))?;
    file.flush()
        .map_err(|err| format!("Failed to flush FLAC: {}", err))?;
    Ok(())
}

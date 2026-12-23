//! Shared streaming backends used by sink/tap modules.

use std::process::{Command, Stdio};

pub(crate) mod ffmpeg;
pub(crate) mod video;

/// An ffmpeg command line.
pub(crate) struct FfmpegCommandSpec {
    pub(crate) program: String,
    pub(crate) args: Vec<String>,
}

impl FfmpegCommandSpec {
    /// The command, reading nothing from stdin.
    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.args(&self.args).stdin(Stdio::null());
        command
    }
}

/// The bytes in one RGBA frame, refused when no buffer could hold it.
pub(crate) fn rgba_frame_bytes(width: u32, height: u32) -> Result<usize, String> {
    let bytes = u128::from(width) * u128::from(height) * 4;
    isize::try_from(bytes)
        .map(|bytes| bytes as usize)
        .map_err(|_| format!("a {width}x{height} picture is too large"))
}

#[cfg(test)]
mod tests {
    use super::rgba_frame_bytes;

    #[test]
    fn a_frame_too_large_for_memory_is_refused() {
        assert_eq!(rgba_frame_bytes(1920, 1080), Ok(8_294_400));
        assert_eq!(
            rgba_frame_bytes(u32::MAX, u32::MAX),
            Err("a 4294967295x4294967295 picture is too large".to_string())
        );
    }
}

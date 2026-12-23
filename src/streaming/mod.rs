//! Shared streaming backends used by sink/tap modules.

pub(crate) mod ffmpeg;
pub(crate) mod video;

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

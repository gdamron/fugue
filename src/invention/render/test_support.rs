//! What the offline render's tests share.

use super::RenderEngine;
use crate::invention::manual_backend::SAMPLE_RATE;

/// A render with `document` loaded.
pub(super) fn loaded(document: &str) -> RenderEngine {
    let mut engine = RenderEngine::new(SAMPLE_RATE);
    engine.load_json(document).unwrap();
    engine
}

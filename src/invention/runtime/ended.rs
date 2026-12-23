//! Whether a one-shot piece has ended, read from its modules' controls.

use indexmap::IndexMap;

use super::ControlSurfaceInstance;

/// Returns whether a one-shot playthrough has ended, observed through module
/// controls rather than the audio graph (safe from any thread while audio
/// runs). `source` names the authoritative module; `None` watches every
/// module exposing an `ended` control (any true wins). Errors when the named
/// module is missing or lacks the control, or when nothing exposes it.
pub(crate) fn end_reached_in(
    surfaces: &IndexMap<String, ControlSurfaceInstance>,
    source: Option<&str>,
) -> Result<bool, String> {
    let mut candidates = 0usize;
    let mut ended = false;
    for (id, surface) in surfaces.iter() {
        if let Some(wanted) = source {
            if id != wanted {
                continue;
            }
        }
        match surface.get_control("ended") {
            Ok(crate::ControlValue::Bool(value)) => {
                candidates += 1;
                ended = ended || value;
            }
            Ok(_) => return Err(format!("module '{}' has a non-boolean 'ended' control", id)),
            Err(_) => {
                if source.is_some() {
                    return Err(format!("module '{}' has no 'ended' control", id));
                }
            }
        }
    }
    if candidates == 0 {
        return Err(match source {
            Some(wanted) => format!("unknown end source module '{}'", wanted),
            None => "no module exposes an 'ended' control; playback would never stop \
                     (use a one_shot sequencer or stop manually)"
                .to_string(),
        });
    }
    Ok(ended)
}

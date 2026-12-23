//! Where an offline render's piece ends.

use super::RenderEngine;
use crate::invention::graph::ended::is_end_output;
use crate::invention::runtime::ended::end_reached_in;

impl RenderEngine {
    /// Scans the most recently rendered block for a rising `ended` gate and
    /// returns the frame index (within that block) where the piece ended.
    ///
    /// `source` names the module whose `ended` output is authoritative; when
    /// `None`, every module exposing an `ended` output is watched and the
    /// earliest high frame wins ("the piece ends when any end gate fires" —
    /// name a source for multi-lane pieces with uneven lanes). `frames` is
    /// the number of valid frames in the last render call, which must not
    /// have exceeded one graph block for the scan to be frame-exact (the
    /// `ended` gate is latched, so a coarser host still cannot *miss* it —
    /// only land on a later frame). A block that processed in pieces (split
    /// by a replayed request, see [`Self::replay`], or by the graph at a
    /// scheduler's entry) is answered for whole, and a module another edit
    /// moved since the render still answers for what it rendered.
    ///
    /// Errors when no invention is loaded, when a named source does not
    /// exist or has no `ended` output, or when `source` is `None` and nothing
    /// in the graph exposes an `ended` output (the render would never stop).
    pub fn scan_end_gate(
        &self,
        source: Option<&str>,
        frames: usize,
    ) -> Result<Option<usize>, Box<dyn std::error::Error>> {
        let graph = self
            .graph
            .as_ref()
            .ok_or_else(|| "no invention loaded".to_string())?;
        let graph = graph.lock().unwrap();

        let mut earliest: Option<usize> = None;
        let mut candidates = 0usize;
        for (id, module) in graph.modules.iter() {
            if let Some(wanted) = source {
                if id != wanted {
                    continue;
                }
            }
            let module = module.module();
            let Some(port) = module.outputs().iter().position(|port| is_end_output(port)) else {
                if source.is_some() {
                    return Err(format!("module '{}' has no 'ended' output", id).into());
                }
                continue;
            };
            candidates += 1;
            // The watch saw every piece of the block; a module's buffers keep
            // only the last.
            let watched = graph.end_watch.as_ref().and_then(|watch| watch.rise(id));
            let rise = watched.unwrap_or_else(|| {
                let block = module.output_block(port);
                let n = frames.min(block.len());
                block[..n].iter().position(|&value| value > 0.5)
            });
            if let Some(frame) = rise.filter(|&frame| frame < frames) {
                earliest = Some(earliest.map_or(frame, |current| current.min(frame)));
            }
        }

        if candidates == 0 {
            return Err(match source {
                Some(wanted) => format!("unknown end source module '{}'", wanted).into(),
                None => "no module exposes an 'ended' output; the render would never stop \
                     (use a one_shot sequencer or an explicit duration)"
                    .to_string()
                    .into(),
            });
        }

        Ok(earliest)
    }

    /// Returns whether a one-shot playthrough has ended, observed via module
    /// controls (the same surface live playback uses; `scan_end_gate` is the
    /// frame-exact alternative for offline rendering).
    pub fn end_reached(&self, source: Option<&str>) -> Result<bool, String> {
        let surfaces = self.control_surfaces.lock().unwrap();
        end_reached_in(&surfaces, source)
    }
}

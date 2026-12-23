//! Delivering a write to a declared control by the route its surface takes.

use super::options::{Queued, Write, WriteOptions, STALE};
use super::{DeclaredSurface, Route, Staged};
use crate::control_request::{ControlIndex, ControlTable, DeclKind, Rank, Refusal, RtValue};
use crate::invention::graph::SignalGraph;
use crate::invention::publish::keep_offline_authored;

pub(super) const QUEUE_FULL: &str = "The control request queue is full; try again";

/// Why a timed write is refused where it cannot wait for its time.
pub(super) const UNTIMED: &str =
    "A timed control write needs a running graph and a declared control";
pub(super) const SCHEDULE_UNTIMED: &str =
    "A schedule write cannot be timed yet: time an edit batch that writes it instead";

/// The control a write is to.
#[derive(Clone, Copy)]
pub(super) struct Target<'a> {
    pub(super) index: ControlIndex,
    pub(super) event: bool,
    pub(super) reserved: bool,
    /// Its key as an authored write names it.
    pub(super) authored: Option<&'a str>,
}

impl DeclaredSurface {
    /// `authored` names the control an authored write is to, as written.
    pub(super) fn deliver(
        &self,
        index: ControlIndex,
        write: Write,
        options: &WriteOptions,
        authored: Option<&str>,
    ) -> Result<Queued, String> {
        let decl = self.table.decl(index).map(|(decl, _)| decl);
        let target = Target {
            index,
            event: decl.is_some_and(|decl| decl.event),
            reserved: decl.is_some_and(|decl| decl.reserved),
            authored,
        };
        let timed = options.time.is_some();
        let route = {
            let mut route = self.route.lock().unwrap();
            if let Route::Building(written) = &mut *route {
                if timed {
                    return Err(UNTIMED.into());
                }
                // Under the route lock, so a bind sees it or it sees the bind.
                self.stage(written, target, write);
                return Ok(Queued::default());
            }
            route.clone()
        };
        match route {
            Route::Building(_) => unreachable!("handled under the lock"),
            Route::Live(port) => self.deliver_live(&port, target, write, options),
            Route::Offline { graph, module_id } => {
                let graph = graph.upgrade().ok_or("The render has been replaced")?;
                let mut graph = graph.lock().unwrap();
                self.check_still(|route| matches!(route, Route::Offline { .. }))?;
                match timed {
                    true => {
                        self.deliver_offline_timed(&mut graph, &module_id, target, write, options)
                    }
                    false => self.deliver_offline(&mut graph, &module_id, target, write, options),
                }
            }
            _ if timed => Err(UNTIMED.into()),
            Route::Inner => Err("This control is set through its development".into()),
            Route::Prepared => Err("This module is being installed; try again".into()),
            Route::Retired => Err("This module has been removed or replaced".into()),
        }
    }

    /// Holds a write for the module being built, which takes what is
    /// `written` as it binds.
    fn stage(&self, written: &mut Vec<Staged>, target: Target, write: Write) {
        let index = target.index;
        match write {
            Write::Value(value) => {
                let held = self.held(index, value);
                if target.event && self.cells.queues_events() {
                    written.push(Staged::Event(index, held));
                    return;
                }
                self.cells.publish(index, held);
            }
            Write::Payload(payload, shown, checked) => {
                self.show(index, shown, Some(payload));
                if let Some(checked) = checked {
                    (checked.record)();
                }
            }
        }
        restage(written, index);
    }

    /// `value` as the module will hold it once it applies it.
    fn held(&self, index: ControlIndex, value: RtValue) -> RtValue {
        let Some((decl, _)) = self.table.decl(index) else {
            return value;
        };
        // A development's number clamps only to a range it declares, which it
        // holds writes within itself.
        let clamp =
            (decl.clamp).filter(|_| self.clamps || matches!(decl.kind, DeclKind::Number { .. }));
        match (value, clamp) {
            (RtValue::F32(number), _) if decl.whole => {
                let (min, max) = clamp.unwrap_or((f32::MIN, f32::MAX));
                RtValue::F32(number.trunc().max(min).min(max))
            }
            (RtValue::F32(number), Some((min, max))) => RtValue::F32(number.max(min).min(max)),
            (RtValue::I32(whole), Some((min, max))) => {
                RtValue::I32(whole.clamp(min as i32, max as i32))
            }
            _ => value,
        }
    }

    /// Applies a write to an offline render's `graph` as it is made.
    fn deliver_offline(
        &self,
        graph: &mut SignalGraph,
        module_id: &str,
        target: Target,
        write: Write,
        options: &WriteOptions,
    ) -> Result<Queued, String> {
        let index = target.index;
        let rank = Rank::new(options.source, options.priority);
        let mut safe = None;
        let applied = match write {
            Write::Value(value) => {
                let applied = graph.apply_control(module_id, index, value, rank);
                // An authored write is kept over the timed edit waiting, if
                // it writes the control as it lands.
                let authored = target.authored.filter(|_| !target.event);
                if let (Ok(true), Some(key)) = (&applied, authored) {
                    let standing = (options.source, options.priority, options.ttl);
                    let authored = options.authored.map(|authoring| authoring.value.clone());
                    let write = (index, value, authored);
                    safe = keep_offline_authored(graph, (module_id, key), write, standing);
                }
                applied
            }
            Write::Payload(payload, shown, checked) => {
                // Resolved before an offline edit installed: it may name what
                // the edit replaced (see `Checked`).
                let generation = checked.as_ref().and_then(|c| c.generation);
                if generation.is_some_and(|seen| seen != graph.offline_edits) {
                    return Err(STALE.into());
                }
                if let Some(checked) = &checked {
                    if !graph.cancel_offline_edit_racing(module_id, &checked.targets) {
                        return Err(STALE.into());
                    }
                }
                let applied = graph.apply_payload(module_id, index, payload, (rank, options.due));
                if applied == Ok(true) {
                    self.show(index, shown, None);
                    if let Some(checked) = checked {
                        (checked.record)();
                        graph.recompile_if_retargeted(module_id);
                        // On this thread, under the render's lock.
                        graph.fit_table_ramps();
                    }
                }
                applied
            }
        };
        match applied {
            Ok(applied) => Ok(Queued {
                safe,
                lost: !applied,
                ..Queued::default()
            }),
            Err(refusal) => Err(refused(&self.table, index, refusal)),
        }
    }

    /// Refuses a write whose module was retired after the route was read.
    pub(super) fn check_still(&self, live: impl Fn(&Route) -> bool) -> Result<(), String> {
        if live(&self.route.lock().unwrap()) {
            Ok(())
        } else {
            Err("This module has been removed or replaced".into())
        }
    }
}

/// Moves `index` to the end of what is staged, written once.
pub(super) fn restage(written: &mut Vec<Staged>, index: ControlIndex) {
    written.retain(|earlier| !matches!(earlier, Staged::Control(staged) if *staged == index));
    written.push(Staged::Control(index));
}

fn refused(table: &ControlTable, index: ControlIndex, refusal: Refusal) -> String {
    let key = table.key(index).unwrap_or_default();
    match refusal {
        Refusal::Invalid => format!("Control '{key}' cannot hold that value"),
        _ => format!("Control '{key}' was not applied ({refusal:?})"),
    }
}

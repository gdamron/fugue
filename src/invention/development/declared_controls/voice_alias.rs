//! The inner controls a key for the whole pool reaches on each voice, for
//! a voice that left the pool (see `super::super::carry`) to hear it too.

use super::*;

impl DevelopmentControls {
    /// Calls `f` with each inner control `control` reaches on the first
    /// of `voices` (inner modules, every voice of the pool), and the value
    /// `value` hands it, when the key reaches every one of them alike: a
    /// key for the whole pool, which a voice that left it still hears. A
    /// key reaching only some voices, or one that fires an event, calls
    /// nothing. Audio thread: allocation-, free- and lock-free.
    pub(in crate::invention::development) fn for_each_voice_alias(
        &self,
        control: ControlIndex,
        value: RtValue,
        voices: std::ops::Range<usize>,
        mut f: impl FnMut(ControlIndex, RtValue),
    ) {
        // An event (a note struck, a trigger) is the pool's own: only the
        // voices still in it take one.
        if self.table.decl(control).is_none_or(|(decl, _)| decl.event) {
            return;
        }
        let index = usize::from(control.0);
        let Some(aliases) = self.aliases.get(index) else {
            return;
        };
        let first = voices.start;
        let on = |v: usize| aliases.iter().filter(move |alias| alias.module == v);
        if voices.clone().any(|v| on(v).count() != on(first).count()) || on(first).count() == 0 {
            return;
        }
        let value = match (self.ranges.get(index).copied().flatten(), value) {
            (Some((min, max)), RtValue::F32(number)) => RtValue::F32(number.max(min).min(max)),
            _ => value,
        };
        for alias in on(first) {
            let kind = alias.kind;
            let converted = kind
                .and_then(|kind| convert(alias.handed(value), kind, alias.clamp, &alias.choices));
            if let Some(value) = converted {
                f(alias.index, value);
            }
        }
    }
}

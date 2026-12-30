//! How the inner controls a development's exposed key reaches take its
//! values: what each alias holds a value as, and which aliases may share a
//! key at all (see `declared_controls`).

use crate::control_request::{integer_domain, ControlDecl, DeclKind, RtValue};

/// `value` as a control of `kind` (clamping to `clamp`) takes it: a number
/// and an integer convert (a fraction never becomes an integer, and a whole
/// number must lie in the integer's domain); anything else must match.
pub(super) fn convert(
    value: RtValue,
    kind: DeclKind,
    clamp: Option<(f32, f32)>,
    choices: &[Option<u32>],
) -> Option<RtValue> {
    let domain = |min, max| integer_domain(min, max, clamp);
    match (kind, value) {
        (DeclKind::Choice(_), RtValue::U32(position)) => choices
            .get(position as usize)
            .copied()
            .flatten()
            .map(RtValue::U32),
        (DeclKind::Number { .. }, RtValue::F32(_)) => Some(value),
        (DeclKind::Number { .. }, RtValue::I32(whole)) => Some(RtValue::F32(whole as f32)),
        (DeclKind::Integer { min, max }, RtValue::I32(whole)) => {
            let (low, high) = domain(min, max);
            (low..=high).contains(&whole).then_some(value)
        }
        (DeclKind::Integer { min, max }, RtValue::F32(number)) => {
            let (low, high) = domain(min, max);
            let whole = number.fract() == 0.0 && number >= low as f32 && number <= high as f32;
            whole.then_some(RtValue::I32(number as i32))
        }
        (DeclKind::Bool, RtValue::Bool(_)) => Some(value),
        _ => None,
    }
}

/// Whether control `alias` takes every value control `first` does, as
/// [`convert`] hands them over: any number (each clamps for itself) or
/// whole number, an integer domain holding `first`'s, every option by name.
/// What a control's own reader makes of a value (a press, a kit's slot)
/// means nothing to one read another way, whatever number holds it.
pub(super) fn takes_all(first: &ControlDecl, alias: &ControlDecl) -> bool {
    if first.reader != alias.reader {
        return false;
    }
    match (first.kind, alias.kind) {
        (DeclKind::Number { .. } | DeclKind::Integer { .. }, DeclKind::Number { .. }) => true,
        (
            DeclKind::Integer { min, max },
            DeclKind::Integer {
                min: own_min,
                max: own_max,
            },
        ) => {
            let (min, max) = integer_domain(min, max, first.clamp);
            let (low, high) = integer_domain(own_min, own_max, alias.clamp);
            low <= min && max <= high
        }
        (DeclKind::Choice(key), DeclKind::Choice(own)) => key
            .iter()
            .all(|option| own.iter().any(|o| o.eq_ignore_ascii_case(option))),
        (DeclKind::Bool, DeclKind::Bool) | (DeclKind::Payload, DeclKind::Payload) => true,
        _ => false,
    }
}

/// How an alias of kind `alias` takes values of the key's kind `first`:
/// whether it can at all, and for a choice, the key's options by the
/// alias's positions. Allocates: control thread, as the development builds.
pub(super) fn reach(first: DeclKind, alias: DeclKind) -> (Option<DeclKind>, Box<[Option<u32>]>) {
    match (first, alias) {
        (DeclKind::Choice(key), DeclKind::Choice(own)) => {
            let positions = key.iter().map(|option| {
                let position = own.iter().position(|o| o.eq_ignore_ascii_case(option));
                position.map(|position| position as u32)
            });
            (Some(alias), positions.collect())
        }
        (DeclKind::Payload, _) | (_, DeclKind::Payload) => (None, Box::new([])),
        _ => (Some(alias), Box::new([])),
    }
}

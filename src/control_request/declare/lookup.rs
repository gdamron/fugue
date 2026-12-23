//! Finding a module's controls and choices in its declarations as it
//! compiles, so neither is numbered by hand beside them.

use std::borrow::Cow;

use super::validate::same_bytes;
use super::ControlDecl;
use crate::control_request::ControlIndex;

/// The index `decls` declares `key` at: the first, for a key declared
/// `key.N`.
///
/// # Panics
///
/// If nothing declares it: a compile error when evaluated in a `const`.
pub(crate) const fn index_of(decls: &[ControlDecl], key: &str) -> ControlIndex {
    let (mut at, mut index) = (0, 0);
    while at < decls.len() {
        if let Cow::Borrowed(declared) = &decls[at].key {
            if same_bytes(declared.as_bytes(), key.as_bytes()) {
                return ControlIndex(index);
            }
        }
        index += decls[at].count;
        at += 1;
    }
    panic!("no control is declared under this key")
}

/// The options a choice control offers for `choices`, in their order, so an
/// option's position is its choice's.
pub(crate) const fn options<T: Copy, const N: usize>(
    choices: &[(&'static str, T); N],
) -> [&'static str; N] {
    let mut names = [""; N];
    let mut at = 0;
    while at < N {
        names[at] = choices[at].0;
        at += 1;
    }
    names
}

/// The choice at `position`, or `None` past the last.
pub(crate) fn choice<T: Copy>(choices: &[(&'static str, T)], position: u32) -> Option<T> {
    choices.get(position as usize).map(|&(_, choice)| choice)
}

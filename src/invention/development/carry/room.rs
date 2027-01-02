//! Which of the voices ringing out fade when there are more than there is
//! room for: those whose note has ended, then those that hold one, the first
//! asked about first.

/// How many are to fade: of those whose note has ended, and of the held.
pub(super) struct Room([usize; 2]);

impl Room {
    /// Room for `room` of the voices in `holding`: whether each holds a note.
    pub(super) fn of(room: usize, holding: impl Iterator<Item = bool>) -> Self {
        let mut rings = [0usize; 2];
        holding.for_each(|holds| rings[usize::from(holds)] += 1);
        let over = (rings[0] + rings[1]).saturating_sub(room);
        Self([over.min(rings[0]), over.saturating_sub(rings[0])])
    }

    /// Whether the next voice fades, which `holds` a note or not.
    pub(super) fn lacks(&mut self, holds: bool) -> bool {
        let over = &mut self.0[usize::from(holds)];
        let fades = *over > 0;
        *over = over.saturating_sub(1);
        fades
    }
}

#[test]
fn a_voice_whose_note_has_ended_makes_room_for_one_that_holds_one() {
    let fades = |room: usize, holding: &[bool]| -> Vec<bool> {
        let mut room = Room::of(room, holding.iter().copied());
        holding.iter().map(|&holds| room.lacks(holds)).collect()
    };
    let voices = [true, false, false, true, false];
    assert_eq!(fades(5, &voices), [false; 5]);
    assert_eq!(fades(3, &voices), [false, true, true, false, false]);
    assert_eq!(fades(1, &voices), [true, true, true, false, true]);
}

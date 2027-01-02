# Module design

This document is for contributors adding or changing a module type, a
development, or a view of running audio, and for reviewers of those changes.
It covers five standing rules:

1. [Behaviour lives in modules with ports](#behaviour-lives-in-modules-with-ports),
   not in properties that change how the graph is read.
2. [Interfaces follow one naming convention](#interface-naming), enforced by
   tests.
3. [Views of running audio show what is heard](#views-show-what-is-heard).
4. [Modules see only their ports and controls](#modules-see-only-their-ports-and-controls),
   never the invention or the graph around them.
5. [A behaviour is native or a development](#native-module-or-development)
   by a fixed test, and that decides where it lives.

## Behaviour lives in modules with ports

When a behaviour can be a module with inputs and outputs, make it one. Do not
add a property to a development or a document that changes how its
connections are interpreted.

Two features were first built the other way and reworked:

- **Sustain pedal.** It was a development-level input mode that broadcast and
  latched a pedal across the development. It is now the `sustain` module
  ([`src/modules/sustain/mod.rs`](../src/modules/sustain/mod.rs)): `gate` and
  `pedal` in, `gate` out. Wired between a note gate and an envelope, it holds
  the gate while the pedal is down. A struck voice rings out because its
  envelope's sustain level is 0, not because anything special happens in the
  graph.
- **Polyphony.** It was a property that replicated a voice into a hidden pool.
  It is now the `divisi` module
  ([`src/modules/divisi/mod.rs`](../src/modules/divisi/mod.rs)): one line of
  `frequency`, `gate` and `velocity` in, `frequency.N`, `gate.N` and
  `velocity.N` out, one set per voice. A line of one gate holds one note at a
  time; a source that holds several (`note_player`) also says which of them
  ends, on a `note_off` output wired to the input of that name
  ([`src/modules/note_off.rs`](../src/modules/note_off.rs)). The voices are
  ordinary modules or developments, declared one by one and connected by
  ordinary connections.
  Replication returns in one place only: a development instance's
  `voice_count`, which builds that many copies of the development behind a
  `divisi` (see the exception under
  [Reviewing a new property](#reviewing-a-new-property)).

Why modules win:

- **Routing stays visible.** Every signal path is a connection someone can
  read, inspect and edit. A property hides routing inside the interpreter.
- **Cases compose.** Two instruments with independent pedals in one
  development are two `sustain` modules. A development-wide pedal property
  cannot express that.
- **Modules combine with everything else.** `sustain` works with any module
  that takes a gate, not one particular envelope.

### Fan-out is explicit

A development fans one exposed name out to several targets by listing the name
more than once:

- Repeating an `inputs` name routes that input to every listed `to` port.
- Repeating a `controls` name makes one write reach every listed inner control
  ([`src/invention/development/declared_controls.rs`](../src/invention/development/declared_controls.rs)).
  One `decay` can reach every voice.

That replaces any "broadcast" mode: the document lists exactly what each name
reaches.

### Reviewing a new property

A config key that shapes a module's own processing is fine. `sample_instrument`
keeps its own voice pool, sized by `voice_count`, inside the module. Push back
on a key whose effect is to rewire, replicate or reinterpret other modules or
connections. Ask whether it could be a module, or a repeated name, instead.

One exception: a development instance may take `voice_count`. Core builds that
many copies of the development behind `divisi`, with every other input and
control fanned out and outputs summed, and shows and saves it as the one
instance it is. The one input it adds is the `divisi`'s own `note_off`, beside
`frequency` and `gate`
([`src/invention/development/voices.rs`](../src/invention/development/voices.rs)).
This is the only key that replicates modules. It exists because the copies are
identical by construction, so no routing is hidden that the document could have
said differently. A piece whose voices differ wires them by hand.

## Interface naming

The names a module exposes (inputs, outputs, controls and config keys) follow
one convention. So do the names a development exposes, and the fields of
formats that feed modules, such as `fugue.score.v1`. An author who knows one
module can then guess the names of the next one.

### Where it is enforced

- [`src/interface_naming.rs`](../src/interface_naming.rs): `naming_problems`
  checks one name and says which rules it breaks.
- [`src/interface_naming/tests/guard.rs`](../src/interface_naming/tests/guard.rs)
  builds every built-in type and checks every name it exposes, plus the rules
  that need the whole interface (pairs, indices, config against controls).
- [`src/interface_naming/tests/developments.rs`](../src/interface_naming/tests/developments.rs)
  checks the developments in `examples/` and in `FUGUE_DOCUMENT_DIRS`.
- A wasm guest's port names are checked as it loads
  ([`src/plugins/wasm.rs`](../src/plugins/wasm.rs)). A problem is printed as a
  warning and the guest still loads. Guests are built outside this repository,
  so refusing one would break music that worked yesterday.

There are no exceptions: a broken rule is fixed by renaming.

### Spelling

- Lower `snake_case`.
- An indexed family is `stem.N`, counting from 0 with no leading zeros and no
  gaps: `level.0`, `level.1`. This holds for ports as well as controls.
- No digits glued onto a word (`in1`). The only exceptions are rate
  multipliers and divisors, `x2` and `d4`.

### Words

| Use                                          | Not                                    |
| -------------------------------------------- | -------------------------------------- |
| `audio`, or `audio_left` with `audio_right`  | `in`, `out`, `left`, `right` alone     |
| `level`, `<x>_level` for linear amplitude    | `gain`, `volume`                       |
| the musical quantity (`level`, `frequency`)  | `cv`                                   |
| the dimension (`waveform`, `filter_type`)    | `type` alone                           |
| seconds, with no suffix                      | `_ms`, `_seconds`                      |
| Hz, with no suffix                           | `_hz`                                  |
| a structured value under its plain name      | `_json`                                |
| the on state for a boolean (`loop`)          | `is_`, `no_`, `enable_`, `disable_`    |
| the moment for a trigger (`start`, `ended`)  | a `_gate` suffix                       |

`master`, `wet` and `dry` stay beside `level`. They are the words musicians
use for those mixes. `_left` and `_right` always come in pairs.

### Shared vocabulary

- **Modulation.** A modulation input is `<param>_mod`, and its amount is the
  control `<param>_mod_depth`. Each needs the other. Examples are
  `frequency_mod` on `oscillator`, `cutoff_mod` on `filter` and `rate_mod` on
  `lfo`.
- **Clocking.** The input that advances a step is `clock` (`step_sequencer`,
  `cell_sequencer`, `control_scheduler`). The `clock` module's outputs are
  `beat`, `beat_d4`, `beat_d2`, `beat_x2`, `beat_x4` and `beat_x8`. The pattern extends
  to new rates without new words.
- **Counts and arrays.** A plural names an array (`cells`, `samples`,
  `zones`). A count is `<noun>_count` (`step_count`, `voice_count`,
  `channel_count`). A config array that sets `level.N` is `levels`, never
  `channel_levels`: the `mixer` takes `levels` and `pans`.
- **Files.** A file a module reads is an `asset`.
- **Sequenced material.** A `cell_sequencer` plays `cells`: `cell_count`,
  `start_cell`, `select_cell`, `next_cell`, `previous_cell`. `start_cell` is
  config read once at build. `select_cell` is a request: it reads back the
  cell last asked for, and playback never writes it. The `cell` output and
  control report the cell playing now and cannot be written.

### Config and controls

- A config key that sets a control's starting value uses the control's key.
  It never respells it (`<type>_<key>`, `<key>_json`, `<key>_enabled`).
- Config is closed: an undeclared key is refused with an error naming the type
  and the key. The `code` module's free-form script parameters go under one
  `params` object, so its config can stay closed.
- Every key in a module's audio-thread control table is also a declared
  control. There is one table, not two that can drift apart.
- Telemetry is read-only. Examples are the `agent` module's `status`,
  `last_*` and `history`, and `cell_sequencer`'s `cell`. Writing one is
  refused.

### Developments and formats

A development names each exposed `inputs`, `outputs` and `controls` entry with
`name`. The old `key` field on controls no longer parses. Exposed names follow
the same rules, and use the musical gesture (`brightness`) rather than the
inner module's key (`cutoff`).

An exposed number control takes the range of the inner control it reaches.
When that range runs past what sounds musical in the development (an lfo
that reaches 100 Hz sweeping a chorus), give one of its entries a narrower
`"range": { "min": 0.05, "max": 10 }`: the control lists it and holds its
starting value and every write within it. A range must lie within the inner
control's own; a definition starting the control outside it starts it at the
nearest end.
Saving a document with a range writes `"minimum_core_version": "2026.11.0"`
or higher, so an older core refuses it rather than dropping the range.

One gesture can move several inner settings, each over its own span and
direction. Give the name a `range` (what the player sees, such as 0 to 1)
and an entry a `"target_range": { "min": 4000, "max": 400 }` in its inner
control's units: a write lands there mapped, ends to ends, so `brightness`
can open one filter while closing another. `"scale": "log"` on that entry
maps by ratio (equal travel, equal musical steps), and the default is
linear. An entry without a `target_range` takes the value unchanged. The
control keeps and reads back its own value, never a target's, and starts at
the value its first entry's map gives its target's own start, unless the
instance configures one.

A mapped control lists nothing borrowed from a mapped first entry's target,
whose units it no longer shares: declare `description` and `unit` on any
entry of its name (several must agree). `scale` on an unmapped entry is the
name's display scale. A `target_range` must lie within its inner control's
range and reach a continuous number (not a whole number, choice, toggle,
event or payload), and a log map needs both ends above zero; a definition
asking otherwise is refused at load, naming the development, the control and
the entry. Saving any of these fields writes `"minimum_core_version":
"2026.12.0"` or higher.

Formats that feed modules use the modules' names. A `fugue.score.v1` step has
`velocity` and `gate_length`, and the score has `root_note`, as the sequencers
do
([`src/invention/score.rs`](../src/invention/score.rs)). A rename changes the
format in place rather than keeping the old spelling as an alias. Closed
formats then refuse the old name, so an old file fails to load instead of
silently losing data.

### Not checked yet

The guard does not yet check these parts of the convention:

- an input that shares a control's name and overrides it (`filter` has
  `cutoff` as both);
- units and roles: unsuffixed seconds, `_beats` for values in beats, and verbs
  only for events;
- nested config fields such as `zones[].root_note`.

Follow them by hand until the typed control tables carry enough to check them.

## Views show what is heard

A view of running audio shows what the listener hears. Today that is the
spectrogram. A future scope, loudness or waveform view follows the same rule.
Each reads the signal after the output stage has processed it, not the mix
before it. Clipping then shows up in the view the way it sounds.

The audio thread mixes every sink into the master block, scaling by
`1/sqrt(n)` for `n` sinks, and hands the finished block to
`MasterObservers::observe`
([`src/invention/graph/process.rs`](../src/invention/graph/process.rs),
[`src/invention/graph/master.rs`](../src/invention/graph/master.rs)). The
observers then shape it as the output stage does:

- **The spectrum tap** (`SpectrumTap::observe_block`,
  [`src/spectrum/tap.rs`](../src/spectrum/tap.rs)) clamps each channel to ±1,
  as the DAC's `write_frame` does
  ([`src/modules/dac/driver.rs`](../src/modules/dac/driver.rs)). It then sums
  the channels and halves them, as the DAC does for a mono device. The
  harmonics of a clipped signal show in the spectrum, and the analysis can
  never overflow. A signal panned hard to one side reads 6 dB below its
  channel peak, and an out-of-phase pair cancels.
- **The master level meter** is the exception
  ([`src/invention/graph/master/levels.rs`](../src/invention/graph/master/levels.rs)).
  Its peak reads the mix before the clamp, per channel, so an over shows
  as a value above 1.0. A meter that stopped at 1.0 could not warn anyone
  that they are clipping. Its RMS reads what the DAC sends a stereo device,
  each channel clamped and non-finite samples silenced, so it says how loud
  the piece is heard, as the browser player measuring its device samples
  does.

Two small differences from the device path are deliberate:

- The DAC folds to mono only for a mono device, and sends a stereo device
  both channels. The spectrogram is always a single mono view.
- The DAC clamps the positive side just below 1.0 so cpal's 24-bit
  conversions do not wrap. The tap clamps at 1.0.

### Adding a view

- Add it as an observer in `MasterObservers`, not as another field threaded
  through every place a graph is built.
- Read the clamped signal unless the view exists to show overs, as the meter
  does. Say which one in the view's documentation.
- Keep the audio-thread side free of allocation and locks. Hand samples
  across with atomics, as the tap and the meter do, and do the analysis off
  the audio thread.
- When no one is reading, do nothing beyond a single relaxed load. The
  spectrum tap does exactly that.

## Stored notes

A module that keeps its notes in the document says so in its description, so
an editor can show and change them without knowing the module's type. Its
factory returns a [`StoredNotes`](../src/traits/stored_notes.rs) from
`ModuleFactory::stored_notes`, and `describe_module` and
`describe_module_types` carry it as `stored_notes`. The step sequencer's:

```json
"stored_notes": {
  "pattern": "pattern",
  "step_count": "step_count",
  "max_steps": 64,
  "root": "root_note",
  "gate_length": "gate_length",
  "offset_range": [-128, 127],
  "pitch_range": [0, 127],
  "step": { "note": "note", "gate_length": "gate_length", "held": "held", "velocity": "velocity", "grace": "grace" }
}
```

It is data only: the controls that hold the pattern, the root note, the step
count and the default gate, the step object's fields, and the ranges a step
can store. `pattern` holds the steps as JSON text, one per clock step, so a
note's start and length count in steps. A note sounds for its gate length, a
ratio of one step, or through the held steps after it. A step's
`velocity` (0 to 1, full when absent) is heard only where the module's
`velocity` output is connected; the step sequencer's grace notes sound at
0.8 times their step's velocity.

An editor changes the notes by writing the whole pattern with one
`apply_edits` `set_control` (see [apply-edits.md](apply-edits.md)). The
module is not rebuilt and keeps its position: the step sounding plays out,
and the next clock edge reads the new pattern. A pattern read from a score
asset (`{"$asset": …}`) is replaced in the document by the written text; the
asset file is never written.

A module that makes its notes as it plays, such as `melody`, declares none.

### A bank of cells

`cell_sequencer` stores a bank of patterns, its `cells`, and plays one at a
time. Its declaration has the same fields, with `pattern` naming the bank
(`"pattern": "cells"`, `"max_steps": 1024`), and one more, `cells`, saying how
the cells play:

```json
"cells": {
  "cell_key": "cells",
  "max_cells": 64,
  "playing": "cell",
  "select": "select_cell",
  "start": "start_cell",
  "mode": "mode",
  "follow_length": "follow_cell_length"
}
```

`playing` reports the cell that plays now, `select` asks for another,
`start` is the config key naming the first, `mode` is `loop` or `one_shot`,
and `follow_length` wraps each cycle at the playing cell's length. A module
that stores one pattern leaves `cells` out.

An editor changes one cell by writing it on its own: `cells.N` takes one
cell's steps as JSON text and replaces cell N, leaving the others as they
are. The write is made as a write of the whole bank, built on a control
thread from the bank the sequencer reads back, so the sequencer takes it as
it takes any bank and nothing restarts: an edit to the playing cell is heard
from its next step. The document records the whole bank, so a bank shared
from an asset becomes this module's own copy on its first edit, and other
sequencers reading the same asset keep playing it unchanged. A cell keeps its
length, trailing rests included: a write of another length, or to a cell past
the bank's end, is refused with the cell's length or the bank's size, and
nothing changes. A cell write is made now: one asked for at a later time
is refused. Cell writes take turns on the module, so several made at once
each land. A cell builds on the bank as last written, which is a bank
written for a later time when one waits: write cells, not banks, while one
is pending. `cells.N` is not listed among the controls; `cells` is.
Reading `cells.N` gives cell N of the bank the sequencer reads back now, so
a bank too large for a module's description (which then names it in
`values_omitted`, with each cell's length) is read one cell at a time.

## Modules see only their ports and controls

A module exposes signal flow and controls. It doesn't reach into the
invention or the graph to find out what it needs. Tempo, key, scale and sync
arrive through inputs and controls, so a module behaves the same wherever it
is patched, and changing what feeds it is an ordinary edit to a connection
or a control.

The `delay` module shows the pattern. Its `division` control times the delay
as a note value, at the tempo on its `bpm` input when that is patched and at
its `bpm` control otherwise
([`src/modules/delay/controls.rs`](../src/modules/delay/controls.rs),
[`src/modules/delay/inputs.rs`](../src/modules/delay/inputs.rs)). It never
asks the invention for a tempo.

Reasoning about the whole graph is left to the people and agents editing it,
and to agent and code modules built for that job. Keeping it out of every
other module keeps modules patchable and predictable, and leaves one place
that sees the whole graph.

## Native module or development

A new behaviour is either a native module, written in Rust here, or a
development: a document that wires existing modules together.

Make it a development when it is a fixed wiring of reusable parts and every
feedback loop in it passes through at least about 1 ms of delay, or it has
no loops. Keep it native when it needs any of these:

- a zero-delay loop, or a short tuned loop that needs polyphony;
- switching between engines;
- voice allocation, or a large bank of voices or tables;
- oversampling or lookahead.

Loops entered at two inputs: a feedback loop that enters a development at
two of its inputs can see a different loop delay at each. A loop without a
declared delay closes through a back-edge one sample late, and the
development picks which of the loop's routes carries it by walking from its
inputs in their declared order, so a signal arriving at one input can travel
the loop a sample longer than one arriving at the other. The delay follows
the order of the inputs and is not guaranteed; that is intended for now.
Declare the delay inside the loop, which every loop in a development should
do anyway, when the lengths must agree.

A module can instead declare that an output holds its value between samples
(`Module::held_output`), as `memory` does. A loop without a declared delay
always hears such an output as it was before the sample, starting from what it
holds as the piece loads, so the loop runs the same whatever order its modules
are listed in or its inputs are declared in.

Atoms, the reusable parts developments are built from, are always native.

That decides where it lives:

- **Core holds the native modules**, including the basic building blocks of
  effects, such as `delay` and `drive`.
- **First-party effect developments live in fugue-packs** as `fugue.effects.*`
  packages, bundled into the CLI release. An effect that grows more advanced
  and nuanced than a building block belongs there: the stereo, ping-pong and
  tape delays, chorus, flanger, compressor and EQ are all built from core
  atoms.

Developments version and get edited like the instrument packs, and keeping
them out of core keeps core a DSP library.

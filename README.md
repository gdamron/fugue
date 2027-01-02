# Fugue

A system for composing algorithmic and generative music.

## Features

- 🎵 **Cross-platform**: Designed to run everywhere
- 📄 **Inventions**: A declarative document format for describing a composition
- 🎚️ **Live control**: Update scales, rhythms, and synthesis parameters in real-time
- 🤖 **MCP Server**: Collaborate with LLM agents

See the [module discovery contract](src/rpc/DISCOVERY.md) for compact type
indexes, configured inspection, live metadata, and response limits.

## Install

This repository is the Fugue core: the Rust library and runtime that play
inventions. The Fugue CLI and MCP app are built and released by the Fugue
product, which documents how to install them; their files are published on this
repository's releases alongside the library archives.

### Use the library

Add the crate as a git dependency (the `fugue` name on crates.io belongs to a
different project). Releases are tagged `v<year>.<month>.<patch>`; add
`tag = "v<version>"` to pin one.

```toml
[dependencies]
fugue = { git = "https://github.com/gdamron/fugue" }
```

Optional cargo features, all off by default:

| Feature | Adds |
|---|---|
| `ffi` | The C ABI over the render engine (`include/fugue.h`). The `fugue-ffi` crate in `ffi/` turns it into the static and dynamic libraries the native, iOS and Android archives ship (`cargo build --release -p fugue-ffi`); building `fugue` itself produces only its rlib. |
| `plugins` | Hosting for WebAssembly component modules (see [Wasm modules](docs/wasm-modules.md)). |
| `rpc-schema` | JSON Schema generation for the runtime RPC types. |
| `score-import` | Importing scores from MusicXML. |
| `spectrogram` | Spectrogram analysis of running audio. |

See [Run an Invention](#run-an-invention) for loading and playing one from Rust.

### Build and run the examples

From a checkout with a Rust toolchain, `cargo run --example examples` plays the
curated inventions in `examples/` (see [Quick Start](#quick-start)). Linux
builds need the ALSA development headers (Debian/Ubuntu:
`sudo apt-get install libasound2-dev pkg-config`).

### Release archives

Each [GitHub release](https://github.com/gdamron/fugue/releases) carries the
library archives this repository's release workflow builds: native builds
named `fugue-<version>-<target>.tar.gz` (macOS arm64, Linux x86_64, Windows
x86_64), plus iOS (`-ios-xcframework`), Android (`-android`) and wasm (`-web`)
archives. Every library archive includes `THIRD_PARTY_LICENSES.txt`, the
license notices for the dependencies built into it; keep that file with any
copy you redistribute. `SHA256SUMS.txt` on the release lists the checksums.

## Quick Start

### Run the Examples

Fugue ships with one example runner that can play the curated JSON inventions in `examples/`.

Start the interactive selector:
```bash
cargo run --example examples
```

Run a specific invention directly by JSON filename:
```bash
cargo run --example examples -- --example simple_tone.json
```

Nested curated examples work the same way:
```bash
cargo run --example examples -- --example developments/voice_library_trio.json
```

Many examples are generative: a melody, chance or noise module with no seed
plays a different performance every run. Pass `--seed <n>` to repeat one:
every unseeded random source then plays a stream derived from `n` and its
module id, and modules with a seed of their own keep it.
```bash
cargo run --example examples -- --example chance_groove.json --seed 7
```
Offline renders take the same seed through `RenderEngine::set_seed`, set
before loading the invention; test renders can also stub agent backends with
`RenderEngine::stub_agent_backends`, so no service or local process is
contacted. `code` and `agent` modules run on wall-clock time, so an invention
using them still varies under a seed.

Current playable examples include:

- `simple_tone.json`
- `modular_adsr_melody.json`
- `filter_envelope.json`
- `filter_lfo_wah.json`
- `lfo_vibrato.json`
- `lfo_tremolo_sync.json`
- `mixer_voices.json`
- `step_sequencer.json`
- `control_scheduler.json`
- `development_file_patch.json`
- `development_inline_patch.json`
- `developments/voice_library_trio.json`

### Development Examples

JSON examples for the new development format live in `examples/`:

- `examples/development_voice.json`: a reusable development document
- `examples/development_inline_patch.json`: registers a development inline
- `examples/development_file_patch.json`: registers a development from a file path

A development exposes its interface by `name`: each `inputs` entry routes a
name `to` an inner module's `to_port`, each `outputs` entry `from` an inner
`from_port`, and each `controls` entry to an inner `module`'s `control`.
Listing one control name more than once fans it out to every target.
Exposed names follow the interface conventions: the musical name of the
gesture (`brightness`), not the inner module's key (`cutoff`).

An instance of a development plays several voices of it with
`"voice_count": N` (1 to 16) in its config: `frequency`, `gate` and
`velocity` go through a `divisi`, every other input and control reaches every
voice, and the outputs are summed through a `mixer`, as a hand-wired piece
sums them. `"reuse_pitch": true` beside it sends a repeated pitch back to the
voice that last played it. An instance with a `frequency` and a `gate` also
takes `note_off`: wired from a `note_player` that has a `voice_count` of its
own, beside the other three, it holds chords, each note until its own key
comes up. The instance is still one module, shown and saved as written.

### Run an Invention

Define your invention in a JSON file:

```json
{
  "version": "1.0.0",
  "title": "My Invention",
  "modules": [
    {
      "id": "clock",
      "type": "clock",
      "config": { "bpm": 120.0 }
    },
    {
      "id": "melody",
      "type": "melody",
      "config": {
        "root_note": 60,
        "mode": "dorian",
        "degrees": [0, 1, 2, 3, 4, 5, 6]
      }
    },
    {
      "id": "voice",
      "type": "voice",
      "config": { "waveform": "sine" }
    },
    {
      "id": "dac",
      "type": "dac",
      "config": {}
    }
  ],
  "connections": [
    { "from": "clock", "to": "melody" },
    { "from": "melody", "to": "voice" },
    { "from": "voice", "to": "dac" }
  ]
}
```

`version` is the invention format's version. A document may also declare
`"minimum_core_version": "2026.11.0"`, the oldest Fugue core (`YYYY.M.P`)
that reads every field it uses. A core older than that refuses to load it,
and names both versions, instead of silently dropping the fields it doesn't
know. A development document, inline or in its own file, can declare its
own. Saving writes the minimum that the document and its inline
development definitions need, and never lowers one already declared: a
development control `range` needs 2026.11.0, a shown control's needs
2026.12.1, and a direction with `changes` needs 2027.1.0. A development
referenced by `path` or `ref` keeps the minimum its own file declares. Cores
released before 2026.11.0 don't know the field and ignore it.

A document may also save where its modules sit on the canvas that shows the
graph, in a `layout` section keyed by module id, in abstract canvas units:

```json
"layout": { "modules": { "melody": { "x": 120, "y": 40 }, "dac": { "x": 360, "y": 40 } } }
```

The layout is presentation only. Nothing is built from it, a reload that
changes only the layout rebuilds nothing, and the `move_modules` edit (see
[docs/apply-edits.md](docs/apply-edits.md)) changes it without touching the
audio. A position for a module the document doesn't have is dropped with a
load warning. A document without a layout saves without the key. The layout
doesn't raise `minimum_core_version`: an older core plays the piece and drops
the arrangement when it saves.

A piece with more than one clock may name the one that leads where a surface
shows a single clock, such as the status summary, with `"main_clock": "<id>"`.
It is presentation only, like the layout: changing it rebuilds nothing, an id
that names no clock of the piece is dropped with a load warning, and an older
core drops it. With none, the piece's first clock leads.

A piece may say what its own picture is while it plays, in `picture`, a JSON
object for the surface that shows the piece to read:

```json
"picture": { "scene": "rain-on-glass", "rain": 0.5 }
```

The engine keeps the object as written and draws nothing: which scenes there
are, and what each may set, is the surface's to say. It is presentation only,
like the layout: a reload that changes only the picture rebuilds nothing, edits
leave it as it was, an older core drops it when it saves, and a document
without one saves without the key. A `picture` that isn't an object, or is
longer than 4,096 bytes as JSON (without spaces), refuses the document.

A module may carry a `name`, what the piece calls it, for surfaces and agents
to show beside its id:

```json
{ "id": "tone", "type": "filter", "name": "Lead filter" }
```

A name is presentation too, with the same rules as the layout: a reload that
changes only names rebuilds nothing, the `name_modules` edit changes them
without touching the audio, a name that is blank or holds a control character
is dropped with a load warning, and an older core plays the piece and drops
the names when it saves. Commands always address a module by its id.

A piece may list the controls it asks a surface to show, in order, each by
module id and control key, with an optional `label` of at most 32
characters:

```json
"shown_controls": [
  { "module": "osc", "control": "frequency", "label": "Brightness" },
  { "module": "mix", "control": "master" }
]
```

Which of them a surface can show, and how many, is the surface's choice. A
listed control's label is what the piece's running controls list for it, in
place of its type's label. The list is presentation too: a reload that
changes only the list rebuilds nothing, removing a module (or replacing it
with one of another type) drops its entries, an older core drops the list
when it saves, and a document without one saves without the key. Unlike a
name, a list that cannot be read refuses the document, naming the module
and the control: a label that is blank, longer than 32 characters or holds
a control or line-break character, a module the piece doesn't have, a
control its module doesn't have, or a control listed twice.

An entry may also narrow its control for this piece, with a `range` inside
the control's own:

```json
{ "module": "tone", "control": "cutoff", "range": { "min": 300, "max": 2000 } }
```

This part is not presentation. While the document lists it, the range holds
every value the control takes, whether from a person, an agent, a script or a
schedule, and the control lists it as its own. Hiding or unpinning the
control on a surface leaves it in force; only an edit or reload to a document
without it lifts it. A module whose value lies outside starts at the nearest
end, with a load warning, and the document keeps the number as written.
Resetting the control to its loaded value goes to that end too, not to the
number as written. A reload that changes a range restarts nothing: a value now
outside moves to the nearest end, and one whose range is lifted stays where it
is. A range follows the rules a development's own follows (see
[module design](docs/module-design.md)): it takes both ends, narrows only a
number control, and lies within the control's range, between whole numbers
where the control takes only those. It is refused on a control another sets
with the rest, such as a melody's `degree.2`. A development's own
`shown_controls` narrow it when it plays as a piece, not where another piece
uses it.

An entry may instead declare a control of the piece's own that moves several
settings at once. It names no module; its `moves` name the settings and the
`target_range` the control's travel lands on in each:

```json
{ "control": "intensity", "label": "Intensity", "value": 0,
  "moves": [
    { "module": "clock", "control": "bpm", "target_range": { "min": 48, "max": 72 } },
    { "module": "mix", "control": "level.0", "target_range": { "min": 0.8, "max": 0.2 } }
  ] }
```

It is read and written like any control, under the module id `piece`, here as
`piece.intensity`. It runs from 0 to 1 unless a `range` says otherwise, and
every write to it sets each setting on a straight line between the two ends,
all at the same moment; a `min` above its `max` moves that setting the other
way. Writing a setting itself holds until the control next moves, and never
moves the control. Loading moves nothing: the control starts at `value`, or,
without one, where its first setting puts it, and every setting starts at its
own value. An authored move is saved as the control's `value` and each
setting's.

A setting is a continuous number, moved within its range, or within the one
the same list narrows it to. No control moves another of the piece's own, and
a piece that declares one has no module named `piece`. A module that is
removed takes its settings with it, and a control left with none goes too. A
piece used inside another as a development does not bring these controls.
Three things they cannot do yet: a schedule cannot name one (schedule its
settings), an edit batch cannot write one (write it live, alone or in a
group), and a write to one timed after another event lands at the start of
the block's next part rather than on the exact sample, its settings still
together.

A piece may list up to 8 `directions`, ways for it to go that whoever plays it
may ask for, each with a `label` of at most 32 characters and what it `means`
in at most 160:

```json
"directions": [
  { "control": "calmer", "label": "Calmer", "means": "Slower and darker.",
    "changes": [
      { "module": "clock", "control": "bpm", "by": -8 },
      { "module": "filter", "control": "cutoff", "to": 600 }
    ],
    "over_beats": 8 },
  { "control": "sparser", "label": "Sparser", "means": "Thin out the arpeggio and keep the bass." }
]
```

A direction's `changes` say exactly what it does. Each names a setting, which
may be one of the piece's own controls (with `piece` as its `module`), and one
of `to` (a number, a switch or a choice), `by` (how far a number moves,
stopping at the end of its range) or `between` (a `min` and a `max` to pick a
number from). `over_beats`, up to 64, is how long its numbers take to arrive,
in beats of the piece's main clock. A direction without `changes` is words
only, for a person or an agent to carry out.

One with `changes` is fired by writing `true` to it under the module id
`piece`, here to `piece.calmer`, and reads `false` again at once. Every change
is made where that write lands, as the same writes made by hand would be, and
none of it is saved; `over_beats` has the numbers go from there in a straight
line, while switches and choices change at the start. Firing it again on the
way moves each `by` on from where it was to arrive. Writing a setting
meanwhile keeps that one and leaves the rest on their way. Two changes of one
direction never reach the same setting. `between` picks again each time, the
same numbers under the same render seed. With no clock left to count on, the
numbers change at once, and those on their way when it goes stay where they
are. One that plays a note is refused while the piece is paused, as the note
would be. As with the piece's own controls, a schedule cannot fire a direction
and an edit batch cannot either.

A direction never reaches a read-only control, text, or a control of a `code`
or `agent` module, through a development or not, and never fires another. A
list that breaks a rule refuses the document, naming the direction. Removing a
module drops the changes that name it, and a direction left with none keeps its
words. A piece used inside another as a development does not bring its
directions. Words alone are presentation, which an older core drops when it
saves.

A piece, or the development a document defines, may list up to 12 everyday
words it is found by, each at most 32 characters:

```json
"keywords": ["lighthouse", "sea fog", "night"]
```

The engine holds no words of its own: it keeps the list with the document,
and every listing of the thing carries it as `keywords`, so a host can
search it: a development's or an invention's content entry and its package
entry carry the same list, read from its document (its manifest may not
declare one). A package other than a development or an invention lists its
keywords in its manifest, and its package listing carries them. Like the
title, the list builds nothing, a document without one saves without the
key, and an older core ignores the list and drops it when it saves. A list
that cannot be read refuses the document, naming the limit: more than 12
words, or a word that is blank, longer than 32 characters or holds a control
or line-break character.

#### Compressed documents

A compressed document is an invention document compressed with gzip (RFC
1952), and nothing else: the same UTF-8 JSON, gzipped. Any gzip tool reads one:

```sh
gunzip -c piece.json.gz
```

and makes one from a JSON document with `gzip -c piece.json > piece.json.gz`.

`Invention::from_file`, and everything that reads a document from a file
(developments by `path`, content discovery, package examples), tells the two
apart by content, not name: a file that starts with the gzip magic bytes
`1f 8b` is decompressed, and anything else is read as JSON, whatever the
file's name. Content discovery lists a workspace's `.json` files, compressed
or not. A document is limited to 16 MiB as read, whether on disk or once
decompressed; a compressed file that expands past that, or that isn't valid
gzip, is refused with a message naming the file and the reason. Fugue
writes documents to disk as plain JSON, and arranges a development's layout
only in a plain JSON file. The reader is `fugue::invention::file`.

Load and run it:

```rust
use fugue::*;

let invention = Invention::from_file("my_invention.json")?;
let dac = Dac::new()?;
let builder = InventionBuilder::new(dac.sample_rate());
let runtime = builder.build_and_run(invention)?;
let running = runtime.start()?;

// Control parameters at runtime
running.tempo().set_bpm(140.0);
running.set_control("melody", "note_weights", ControlValue::String("[1, 0.5, 1]".into()))?;
```

### Audio Output

Live playback opens the system's default output device. These environment
variables change that for any host built on the core (`fyug serve` and `fyug
play`, named `fugue` in older installs, or your own program). Set them in the environment that starts the
process: a daemon that is already running keeps the device it started with.

| Variable | Effect |
|---|---|
| `FUGUE_OUTPUT_DEVICE` | Play to the output device with exactly this name instead of the default, e.g. `FUGUE_OUTPUT_DEVICE="BlackHole 16ch"`. Unset or empty means the default output. |
| `FUGUE_AUDIO_DIAGNOSTICS_LOG` | When set, log each audio callback that misses its deadline to stderr. |

The device name must match exactly, including case and spaces; if several
devices share it, the first is used. A name that matches no device is an
error, raised when playback starts, that lists the devices available, and
nothing plays: Fugue never falls back to the default output. If the named
device goes away while playing, Fugue waits for that device to return rather
than moving to another one.

#### Capturing audio as an agent

An agent that needs to hear or measure what it plays should send it to a
virtual loopback device such as
[BlackHole](https://github.com/ExistentialAudio/BlackHole), named exactly,
and record from that same device:

```sh
FUGUE_OUTPUT_DEVICE="BlackHole 16ch" fyug serve --rpc 127.0.0.1:<port> &
# Fugue writes the first two channels; keep exactly those.
sox -t coreaudio "BlackHole 16ch" capture.wav remix 1 2 trim 0 5
```

Never capture through the default output: it is the listener's speakers or
headphones. Name the loopback device every time, so that if it is missing the
run fails with the device list instead of playing out loud. Avoid names that
are themselves aliases for the system output, such as ALSA's `default` or
`pipewire` on Linux. Start the host after the loopback device exists, so the
graph is built at that device's sample rate. To list the device names without
opening any device, start playback with the variable set to a name that
cannot exist and read the list in the error.


## CLI and REPL

The `fugue` command-line host is built and released by the Fugue product (see
[Install](#install)). It provides playback, rendering, daemon, and interactive
REPL commands, while this repository stays focused on the core library and
runtime.

```bash
fugue repl
```

### Example Session

```
fugue> new My Jam
Created invention 'My Jam' with DAC.
fugue> add clock1 clock
Added clock 'clock1'.
fugue> add melody1 melody
Added melody 'melody1'.
fugue> add osc1 oscillator
Added oscillator 'osc1'.
fugue> connect clock1 gate melody1 gate
Connected clock1:gate -> melody1:gate
fugue> connect melody1 frequency osc1 frequency
Connected melody1:frequency -> osc1:frequency
fugue> connect osc1 audio dac audio
Connected osc1:audio -> dac:audio
fugue> set clock1 bpm 140
clock1.bpm = 140
fugue> controls clock1
clock1:
    bpm                 120  (60 - 300, default: 120) Tempo in beats per minute
fugue> types
(lists all module types with ports and controls)
fugue> quit
```

Type `help` for the full command reference.

## Browser Playback

The JavaScript browser player is published to npm as
[`@ilusiv/fyug-js`](https://www.npmjs.com/package/@ilusiv/fyug-js). This
repository owns the Rust engine and wasm exports that package consumes.

## YouTube Live Streaming

Native hosts can add a `youtube_sink` as a composable streaming tap. Audio is
passed through unchanged while a copy is sent to YouTube through `ffmpeg`.
Broadcast creation, scheduling, and privacy are managed in YouTube Studio.

Put the stream key from YouTube Live Control Room in the environment and keep it
out of invention JSON:

```sh
export YOUTUBE_STREAM_KEY='your-stream-key'
```

```json
{
  "id": "youtube",
  "type": "youtube_sink",
  "config": {
    "background_video": "./loop.mp4"
  }
}
```

The default profile is RTMPS, 1920x1080 at 30 fps, H.264 at 10 Mbps, AAC stereo
at 128 kbps, and a two-second GOP. Without `background_video`, the sink emits
black video so an audio-only invention still produces a valid A/V stream. The
sink has the same `audio`, `audio_left`, and `audio_right` inputs and outputs as
`rtmp_sink` and never lets streaming failure alter the pass-through signal.

Configuration overrides include `server_url`, `resolution` or `width`/`height`,
`fps`, `video_bitrate`, `audio_bitrate`, `video_encoder`, `audio_encoder`,
`gop_duration` (seconds), `ffmpeg_path`, `monitor`, `soft_clip`, `buffer_frames`, and
`video_queue_frames`. Set `tee_to_disk` to a local media path (for example,
`./broadcast.mkv`) to archive the encoded broadcast without a second encoding
pass. An archive write failure does not stop the network stream. Use
`stream_key_env` to name a different environment
variable. An explicit `stream_key_env` wins over `stream_key`; inline
`stream_key` is supported for convenience but is retained in invention/runtime
snapshots. In all modes, the resolved destination is necessarily passed to the
local `ffmpeg` process and may be visible to users who can inspect process
arguments.

`ffmpeg` must be installed and available in `PATH`. A real ingestion smoke test
is opt-in and should target an operator-created unlisted broadcast:

```sh
FUGUE_YOUTUBE_SINK_REAL_FFMPEG=1 \
  cargo test --lib real_youtube_ingestion_smoke -- --ignored
```

## MCP Server (AI-Driven Composition)

The `fugue-mcp` server is built and released by the Fugue product with the CLI
(see [Install](#install)). It exposes the runtime API as tools and talks to
`fugue serve` over the shared runtime RPC protocol.

## Design Docs

How the engine is meant to work, and why. Read the one that covers the code
you are changing before you change it.

- [Control model](docs/control-model.md): how every control change becomes a
  request the audio thread applies, and who wins when writes conflict.
- [Musical time](docs/musical-time.md): samples, conditions and clock beats,
  and where a score's notation ends and an invention's interpretation begins.
- [Module design](docs/module-design.md): behavior lives in modules with
  ports, interfaces follow one naming convention, views of running audio
  show what is heard, modules see only their ports and controls, and when a
  behavior is a native module or a development.
- [Wasm modules](docs/wasm-modules.md): the world a guest component
  implements, how it writes its outputs, and moving a guest to a new version.
- [Shared runtime](docs/shared-runtime.md): how clients find, edit and
  recover from lost replies to the one daemon that plays the music.
- [DSP provenance](docs/dsp-provenance.md): what may be ported from other
  projects, what must be written clean-room, and where tables and samples
  come from.
- [Atomic structural edits](docs/apply-edits.md) and
  [authored inspection](docs/authored-inspection.md): changing and reading the
  running invention's document.

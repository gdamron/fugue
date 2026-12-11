# Module discovery

Discovery separates registered type names, type defaults, supplied configuration,
and existing instances. It does not search available-but-unregistered content.

## Requests

`describe_module_types` defaults to a terse index. Optional `types` selects exact
registered names; `detail: "full"` requests default-config metadata:

```json
{"schema_version":1,"kind":"command","command":"describe_module_types","types":["divisi","mixer"],"detail":"full"}
```

`describe_module` accepts exactly one of `type` or `module_id`:

```json
{"schema_version":1,"kind":"command","command":"describe_module","type":"mixer","config":{"channel_count":8}}
```

```json
{"schema_version":1,"kind":"command","command":"describe_module","module_id":"mix"}
```

Omitted or null config means type defaults. Supplied config uses the same factory
validation, defaults and clamping as live module creation (`add_module`/`swap_module`).
For example, mixer currently defaults a wrong-typed channel count while divisi
rejects an out-of-range voice count. Inspection adds no stricter module validation.
Invention-document `$asset` expansion is not part of these live factory calls.

## Responses and provenance

RPC responses nest the discovery payload under `discovery` (`kind: "module_types"`)
or `description` (`kind: "module_description"`). MCP returns that payload as one
compact JSON text block. The nested discovery `schema_version: 1` versions this
contract independently of the RPC envelope's schema version. This replaces the
previous unversioned full catalog shape; update discovery consumers together.

The terse payload is `{schema_version, registry_scope, types}`. Full catalogs also
include `metadata_source: "type_defaults"`, `sample_rate`, and `details`. Each
detail has `status: "available"` with `type_name`, ports, controls and `is_sink`, or
`status: "unavailable"` with a type name and explicit error; either may carry
`about` (below). An unavailable entry
has no fabricated empty ports or controls. A type requiring config may appear in
the index even though its defaults cannot be inspected.

Single-module responses include `metadata_source` (`type_defaults`,
`supplied_config`, or `running_instance`), sample rate, type name, ports, controls,
`is_sink`, and `control_values`. Live responses also include `module_id`, and
`name` when the piece names the module.
Control metadata's `default` remains the declared default; `control_values` carries
the inspected initial or current values. Unsupported value reads are omitted.
An empty controls array is valid only after successful inspection of a module
that exposes no controls.

A value larger than 8,192 serialized bytes (`MAX_DESCRIBED_VALUE_BYTES`), such
as a cell sequencer's whole bank of cells, is left out of `control_values` and
of its control's listed `default`, and named in `values_omitted` by control key
with its size: `{"cells": {"bytes": 33408, "cell_lengths": [1, 2, ...]}}`. For
a bank of cells, `cell_lengths` gives each cell's length in steps, in order, so
the bank can be shown without reading it. Read a left-out value with
`get_control`: whole, or for a bank, one cell at a time as `cells.N`, which a
cell past the bank's end refuses as a write to it would. If values each under
the budget still add up past the response limit, the largest are left out too,
without `cell_lengths`. `values_omitted` is absent when nothing is left out,
so a description with no large value is unchanged. A control listing applies
the same rule.

An entry for a builtin type carries `about`: one plain sentence, at most 160
characters, on what the type does to the sound, in the words of someone
hearing it ("Makes a sound darker or brighter, muffled or thin, by taking away
some of its highs or lows."). It is there to choose a type by, so a full
catalog lists it for every builtin type, an unavailable entry included, and so
does `describe_module` for a `type`; the description of a running `module_id`
leaves it out, and so does a development. The sentences are one table,
`src/modules/about.rs`, and a test fails when a builtin type has none.

Labels are presentation, listed only where they say more than the id tidied
into words (`root_note` is "Root note", `bpm` "BPM"), so a surface tidies any id
that has none. An available entry or module may carry `label` (the type's),
`input_labels` and `output_labels` (by port). A control may carry `label`,
`option_labels` (by choice option) and `widget`, the editor its module prefers
(`knob`, `slider`, `stepper`, `segmented` or `menu`). Nothing addresses a
module, port, control or option by its label; a surface shows the piece's
module name first, then the type's label, then the tidied id.

Types are unique and sorted lexicographically. Full entries follow the same
order; controls are sorted by key. Ports retain their declared order because
port indices have meaning.

## Registry lifetime

While an invention is loaded, discovery uses its current registry, including
registered developments (`registry_scope: "running"`). While idle, only built-ins
are available (`"builtins"`); instance requests fail. Built-ins depend on platform
and compiled features.

Results are uncached. Successful reloads immediately expose updated definitions
and remove unregistered types; failed reloads leave the last good registry intact.
Instance inspection reads captured instance ports and live control surfaces
without rebuilding. Swaps, removals and unloads are reflected on the next call.
Clients must requery after those operations and after reconnecting to a daemon.

## Limits and errors

- A `types` filter accepts 1–64 names. Duplicate names are collapsed; unknown
  names fail the entire query. Full discovery inspects at most 64 types per call.
- Selector names/IDs accept 1–256 UTF-8 bytes. Config accepts at most 16,384
  serialized UTF-8 JSON bytes.
- A successful discovery payload is at most 65,536 serialized UTF-8 JSON bytes.
  The MCP result envelope is additionally limited to 131,072 bytes; JSON-RPC
  framing is outside that limit. Oversized responses are errors, never truncated
  successes. Narrow the type filter or inspect a single module.
- RPC error codes are `invalid_request`, `unknown_module_type`, `unknown_module`,
  `module_build_failed`, and `response_too_large`. MCP preserves the RPC error
  name and message in its error response. Full catalogs embed per-type inspection
  failures; individual inspection calls return an error directly.

Inspection runs on the control thread and never starts audio, recording, or
streaming. Sink inspection validates config without opening destinations or
launching ffmpeg, so it does not guarantee external output readiness. Sample
assets may be read. Wasm construction may execute guest code and is explicitly
unavailable for type/config inspection; inspect an existing instance instead.
Custom factories with build-time effects must override `build_for_inspection`
with a metadata-only implementation or an error. Nested development builds
preserve inspection mode.

# `fugue.pkg.json` manifest

Every Fugue extension — `module`, `development`, `invention`, `skill`,
`agent`, `sample-pack`, `policy` — ships with a `fugue.pkg.json` at its
root. This file is the shared manifest format that the `fyug install`
pipeline, the daemon, and the MCP server all read.

The Rust source of truth is [`PackageManifest`](manifest.rs). Validation
helpers live in [`validate.rs`](validate.rs); the entry points are
`parse_str`, `parse_path`, and `validate`.

## Schema

For the proposed shared catalog and import contract, including bundled starter
content, see [Musical content identity and resolution](CONTENT_IDENTITY.md).

| Field         | Type                      | Required | Notes                                                                         |
| ------------- | ------------------------- | -------- | ----------------------------------------------------------------------------- |
| `id`          | string                    | yes      | Reverse-DNS, ≥3 lowercase segments (`fugue.ns.name`).                         |
| `version`     | string                    | yes      | Semver.                                                                       |
| `kind`        | string enum               | yes      | One of `module`, `development`, `invention`, `skill`, `agent`, `sample-pack`, `policy`. |
| `license`     | string                    | yes      | SPDX identifier. Phase 1 does not look it up against the SPDX list.           |
| `attribution` | string                    | no       | The credit the license asks to be shown with the content, one line. Listings show it beside the license. |
| `authors`     | array of `{name, url?}`   | yes      | At least one entry; `name` must be non-empty.                                 |
| `description` | string                    | no       | One-line summary.                                                             |
| `keywords`    | array of strings          | no       | At most 12 everyday words the package is found by, each at most 32 characters. A `development` or `invention` declares its keywords in its entry document instead, and its package listing carries that list. |
| `homepage`    | string                    | no       | Project / docs URL.                                                           |
| `targets`     | array of string enum      | yes      | At least one of `external-agent`, `in-graph-agent`.                           |
| `requires`    | object                    | no       | Declared runtime requirements (see below).                                    |
| `deps`        | array of `id@req` strings | no       | Other Fugue packages this one depends on. Phase 1 shape-checks only.          |
| `policies`    | array of `id@req` strings | no       | Policy packages a `skill` or `agent` requires (see [Policies](#policies)).    |
| `skills`      | array of `id@req` strings | no       | Skill packages an `agent` composes (see [Agents](#agents)).                    |
| `examples`    | array of paths            | no       | Example invention or development documents in a `skill` (see [Skills](#skills)). |
| `entry`       | object                    | yes      | Kind-specific entry point (see below).                                        |
| `signing`     | `{key, signature}`        | no       | Reserved for Phase 2; accepted but not enforced.                              |

### `requires`

```json
{
  "mcp-tools": ["fugue"],
  "capabilities": ["random", "time", "fs:read:samples/", "net:example.com"]
}
```

Recognized capability prefixes: `random`, `time`, `fs:read:<scope>`,
`fs:write:<scope>`, `net:<host>`. Unknown prefixes are a validation
error so typos surface at install time.

### `entry`

The `entry` block is keyed by the kind's expected entry field. Validation
rejects manifests whose `entry` shape doesn't match `kind`.

| `kind`        | `entry` shape                 |
| ------------- | ----------------------------- |
| `module`      | `{ "wasm": "<path>" }`        |
| `development` | `{ "development": "<path>" }` |
| `invention`   | `{ "invention": "<path>" }`   |
| `skill`       | `{ "skill": "<path>" }`       |
| `agent`       | `{ "definition": "<path>" }`  |
| `sample-pack` | `{ "samples": "<path>" }`     |
| `policy`      | `{ "policy": "<path>" }`      |

A `sample-pack`'s entry file (conventionally `samples.json`) has its own
kind-specific schema — licensing, attribution, sample rates, tags, and
slice points. See [SAMPLE_PACK.md](SAMPLE_PACK.md).

## Policies

A `policy` package is one Markdown file of shared rules or reference knowledge
with no triggers. Skills and agents list the policies they need in `policies`
instead of restating the rules:

```json
{ "kind": "skill", "policies": ["fugue.example.mixing-policy@^0.1.0"], "entry": { "skill": "SKILL.md" } }
```

- Only `skill` and `agent` packages may declare `policies`; on any other kind
  the field is a validation error, even when empty.
- Policies are flat: a policy package declares no `deps` and no `policies`.
- A policy is pinned, not live. The resolver walks `policies` alongside
  `deps` (`resolve_package`), chooses one version per policy id however many
  packages require it, and locks it like any dependency: one lockfile entry
  of kind `policy`, with its integrity hash, and an `id@version` edge in each
  requirer's `dependencies`. A requirement that resolves to a package of
  another kind fails resolution, naming the id and that kind.
- The entry must be a `.md` file inside the package that does not open with a
  YAML frontmatter block, which an agent host would discover as a skill.
  `check_policy_entry` checks this once the package is on disk.

## Skills

A `skill` package's entry is a `SKILL.md` that opens with a YAML frontmatter
block giving the skill's `name` and `description`, which agent hosts use to
discover it. Its `examples` list example invention or development documents
the skill points to:

```json
{ "kind": "skill", "policies": ["fugue.example.mixing-policy@^0.1.0"], "examples": ["examples/groove.invention.json"], "entry": { "skill": "SKILL.md" } }
```

- Only `skill` packages may declare `examples`; on any other kind the field is
  a validation error, even when empty.
- `check_skill_package` checks the files once the package is on disk. The
  entry must be a regular file named `SKILL.md` inside the package, reached
  without symbolic links and outside `.git`. Its frontmatter `name` and
  `description` must be present and non-empty, and `name` must be host-safe:
  1 to 64 lowercase letters, digits and hyphens. Each `examples` path must be
  a regular file in the package that parses as an invention or development
  document (a schema check, not a build).
- A body link to `policies/<package-id>.md` for a policy the manifest's
  `policies` does not list is returned as a warning, not a failure. That link
  is how a skill body points at a policy it requires.

## Agents

An `agent` package composes a persona with the skills and policies it needs,
all declared on its manifest so the lockfile resolves them:

```json
{ "kind": "agent", "skills": ["fugue.example.groove@^0.1.0"], "policies": ["fugue.example.mixing-policy@^0.1.0"], "entry": { "definition": "agent.json" } }
```

- Only `agent` packages may declare `skills`; on any other kind the field is a
  validation error, even when empty.
- A skill is locked like a dependency, once per id however many requirements
  name it, with an `id@version` edge in the agent's `dependencies`. A
  requirement that resolves to a package of another kind, or to a skill whose
  `targets` lack `in-graph-agent`, fails resolution naming the id.

The definition file (`entry.definition`) holds only what the agent is:

```json
{ "system_prompt": "You are a groove agent...", "default_tools": ["fugue.set_control"], "default_model": "a-model-id" }
```

| Field | Required | Notes |
|---|---|---|
| `system_prompt` | yes | The persona: non-empty text. |
| `default_tools` | no | Tool names the agent starts with; none when absent. |
| `default_model` | no | When absent, the host's configured model applies. Not checked against any model list. |
| `id`, `version` | no | When present, must equal the manifest's. |

Any other field, `skills`, `policies` and `kind` included, is an error naming
the field: requirements belong on the manifest. `check_agent_package` checks
the file once a package is on disk (installers and pack checkers call it); it
refuses a definition that is missing, outside the package, reached through a
link, or not a JSON object, naming the path.

`resolve_agent("id@requirement", packages_dir)` (or `resolve_agent_package`
for a package directory) resolves an agent from installed packages alone,
under the lockfile governing a frozen session, on a control thread and never
the network. Its system prompt joins, separated by blank lines: the persona;
each policy once, the agent's own `policies` first and then each skill's in
`skills` order; and each skill's `SKILL.md` body without its frontmatter, in
`skills` order. The result also reports the model (absent when unset), the
tool list and each prompt part's size in characters. A missing package, an
unsatisfiable requirement or two requirements with no common version fails
before anything loads, naming the package. Resolution is non-backtracking
like every other: the first version chosen for an id must satisfy every
later requirement on it.

## Examples

One per kind lives in [`examples/`](examples/):

- [`module.json`](examples/module.json)
- [`development.json`](examples/development.json)
- [`invention.json`](examples/invention.json)
- [`skill.json`](examples/skill.json)
- [`agent.json`](examples/agent.json)
- [`sample-pack.json`](examples/sample-pack.json)
- [`policy.json`](examples/policy.json)

These files are exercised by `tests/pkg_manifest_test.rs`, so they stay
in sync with the validator. The sample-pack entry file has its own
example, [`sample-pack.samples.json`](examples/sample-pack.samples.json),
exercised by `tests/pkg_sample_pack_test.rs`.

## Initial Scope

This module owns the manifest type and its validation only. Resolution,
installation, lockfile, capability enforcement at runtime, and signature
verification will be implemented in a future phase.

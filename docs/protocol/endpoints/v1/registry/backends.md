# GET /registry/backend/list

Lists installable backends from the registry. The daemon fetches the registry
index from a hardcoded GitHub Pages URL (see
`docs/superpowers/specs/2026-05-29-backend-registry-design.md`) and applies
per-host compatibility filtering before responding. By default, incompatible
entries are excluded; the client can opt in to seeing them with
`include_incompatible=true`.

The full registry catalog (every entry the index publishes) is **not**
exposed verbatim — the daemon only returns what's installable on the current
host, plus the index's own metadata (generation time, schema version,
optional `index_stale` marker on a per-entry basis).

## Auth

- **Required scope:** `settings`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `settings` scope get `403 scope_denied`.

## Request

```
GET /registry/backend/list?include_incompatible=false&kind=wasm&online=true&q=openai
```

| Query parameter | Type | Default | Notes |
|---|---|---|---|
| `include_incompatible` | bool | `false` | When `true`, entries with no compatible asset are returned with `compatibility.compatible = false`, a `compatibility.reason` and, when it is a usual one, a `compatibility.cause`. |
| `kind` | `"wasm" \| "subprocess"` | (none) | Filter by transport. |
| `online` | bool | (none) | Filter by online vs local. |
| `q` | string | (none) | Case-insensitive substring match against `name` and `description`. |

## Response

```json
{
  "schema_version": 1,
  "generated_at": "2026-05-29T18:00:00Z",
  "backends": [
    {
      "id": "voxtral",
      "backend_id": "app.super-stt.voxtral",
      "source": "github.com/jorge-menjivar/super-stt-whisper",
      "version": "0.2.0",
      "name": "Voxtral",
      "description": "…",
      "license": "Apache-2.0",
      "kind": "subprocess",
      "contract": "v4",
      "min_client": "0.3.0",
      "allowed_hosts": [],
      "online": false,
      "supports_gpu": true,
      "supports_cpu": true,
      "supports": ["gpu", "cpu"],
      "models": [
        { "name": "voxtral-mini", "provider": "",
          "supported_devices": ["cpu", "gpu"],
          "role": "transcription", "accepts_context": false,
          "clones_voices": false, "reports_word_confidence": false }
      ],
      "secrets": [],
      "options": [],
      "compatibility": {
        "compatible": true,
        "selected_asset": {
          "target": "x86_64-unknown-linux-gnu",
          "accel": "cuda",
          "cuda_major": 12,
          "cuda_sm": 86,
          "cudnn": false
        }
      },
      "builds": [
        { "accel": "cuda",   "size": 734003200, "on_disk": true },
        { "accel": "vulkan", "size": 152043520 },
        { "accel": "cpu",    "size": 98566144 }
      ],
      "installed_version": "0.1.0",
      "update_available": true
    }
  ]
}
```

`id` is the registry key from `registry.toml`. `backend_id` is the backend's
reverse-DNS identifier, declared by `[backend].id` in its release manifest —
`null` for an entry that predates the field. The two are maintained
independently: neither is derived from the other.

The install directory is named by `backend_id`, falling back to `id` when
`backend_id` is `null` — see
[`POST /registry/backend/install`](./install.md#request) for the full rule. A client
computing the path must apply that fallback rather than assume either field.

`models[].provider` is always an empty string. It is emitted so clients that
require the key can still parse the response, and carries no information —
identify a model by `(name, source)` instead. It will be removed.

`models[].supported_devices` names the runtimes a model can use: `"cpu"`,
`"gpu"`, or the `"none"` sentinel for a model that runs remotely. It is a
property of the *model*, not of this host — see
[`GET /backend/list`](../backends.md) for narrowing it to the devices the
installed build actually provides.

`models[].role` is `transcription`, `post_processor` or `synthesis`, as the
backend's manifest declares it. `models[].accepts_context` is `true` for a
speech-to-text model declaring
[`accepts_context = true`](../../../backend/config.md#models), and for one of a
backend still declaring the deprecated `[capabilities] context = true`: the
daemon hands it the user's
[dictation context](../../../backend/contract.md#request-headers). It is `false`
for every other model, including a synthesis model of the same backend, and for
every model of an index published before the field existed.

`models[].clones_voices` is `true` for a synthesis model with `cloned` in its
[`voice_kinds`](../../../backend/config.md#models): it speaks in the voices the
user [cloned](../tts/voice.md). It is `false` for every other model, and for
every model of an index published before the field existed.

`models[].reports_word_confidence` is whether a transcription model returns
per-word confidence, as its
[`reports_word_confidence`](../../../backend/config.md#word-confidence)
declares. It is `false` for every other model, and for every model of an index
published before the field existed.

`supports` lists what the backend can do, so a client reads it from one field
rather than walking the models or reading a flag per fact:

| Entry               | When                                                           |
|---------------------|----------------------------------------------------------------|
| `gpu`               | A model can run on a GPU, as `supports_gpu` says.              |
| `cpu`               | A model can run on the CPU, as `supports_cpu` says.            |
| `online`            | A model runs remotely, as `online` says.                       |
| `dictation_context` | A model takes the user's dictation context (`models[].accepts_context`). |
| `voice_cloning`     | A model speaks in cloned voices (`models[].clones_voices`).    |
| `word_confidence`   | A model returns per-word confidence (`models[].reports_word_confidence`). |

It is worked out from the models, never declared. `online`, `supports_gpu` and
`supports_cpu` stay beside it for clients from before the list. Read it as
strings and skip an entry you do not know: entries are added as backends learn
to do more. An index published before the list has none, and reads as empty.

Per-entry fields beyond what `index.json` carries:

- `compatibility.compatible` — `true` if a matching asset exists for this host.
- `compatibility.selected_asset` — the asset the daemon would install. Only
  the selection axes (target/accel/cuda_*/cudnn) are reported; URL + hash are
  internal. `accel` is a string for a build carrying one runtime, and an array
  for one carrying several — the same two spellings
  [`backend.toml`](../../../backend/config.md#assets) accepts.
- `builds` — every framework this machine can run a build of the backend on,
  best first, each with its build's download `size` in bytes (every part
  counted). The first is `selected_asset`'s: what an install picks when none is
  asked for. A client switching an installed backend to another framework (see
  the [device](../pipeline/device.md) endpoints) reads the download that costs
  from here, and installs it with `POST .../install` and that `accel`.
  `on_disk` is `true` for a build already on this machine: the one installed,
  or one an install of another framework's build replaced, which the daemon
  keeps. Installing it downloads nothing. Absent means `false`. Absent for a
  WASM backend, which has one build.
- `compatibility.cause` — which of the usual causes makes `compatible` `false`,
  for a client to say in its own words and the user's language:

  | Cause | When |
  |---|---|
  | `no_build_for_system` | The backend has no build for this operating system. |
  | `no_build_for_processor` | It has builds for this operating system, but none for this type of processor. |
  | `no_supported_gpu` | It has builds for this operating system and processor, but they need a GPU, and none found here can run one of them. |

  Absent when the entry is compatible, when `needs_client_update` is `true`,
  when anything else blocks it, and from a daemon older than the field. Treat a
  value you do not know as absent. `reason` stays the technical detail.
- `compatibility.reason` — present only when `compatible = false`. The technical
  detail, in English, for a log or a bug report.
  A backend whose [`contract`](../../../backend/config.md#contract-generations)
  generation this daemon does not know is reported here too — before any
  asset question — as `needs Super Voice <min_client> or newer (backend contract
  <contract>); this is <daemon version>`. `POST .../install` and
  `POST .../update` return the same sentence as their `422 incompatible`
  `message`, so the fix is stated wherever the block is met.
- `compatibility.needs_client_update` — `true` when the block is the contract
  generation rather than this host's hardware. Such an entry is listed even
  without `include_incompatible`: the toggle is for hardware a machine will
  never satisfy, and the remedy here is an update the user can act on.
- `installed_version` — present if the backend is already installed on this
  host, regardless of its registry status. Read from the installed
  `backend.toml` on every request, so it reflects what is on disk now rather
  than what the daemon saw at startup. It is the same read that fills
  [`version` on `GET /backend/list`](../backends.md), so the two never disagree.
- `update_available` — whether `version` is newer than `installed_version`,
  compared as semver. The daemon decides this rather than leaving each client
  to re-derive it: the daemon is the side that reads the installed manifest and
  owns the index, so it is the only one that can answer without duplicating
  both. The daemon matches an installed backend to this entry by `source`, so
  a backend installed from a custom repository or a local directory is matched
  the same way one installed from the registry is. `false` when nothing is
  installed, when the backend was installed from a folder, when the installed version is at or ahead of the index's, when
  either version does not parse — so a stale or older index never advertises a
  downgrade — or when `compatibility.compatible` is `false`, since a release
  this host cannot install is not an update the user can take. Clients that want to *show* the versions still have both fields.

## Failure modes

| Status | Cause |
|---|---|
| `503` | Registry index unreachable and no cache. Body: `{"error":"registry_unavailable"}`. |
| `200` with empty `backends` | Registry reachable, but no entries match the filters. |

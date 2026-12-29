# POST /registry/backend/preview

Resolves an install source and describes the backend it would install, without
installing it. Same body as
[`/registry/backend/install`](install.md), same resolution, and the answer is
the shape [`/registry/backend/list`](backends.md) already returns.

## Auth

- **Required scope:** `settings`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `settings` scope get `403 scope_denied`.

## Request

The three body shapes `/registry/backend/install` accepts — provide exactly one.

```json
{ "repo_url": "github.com/your-name/your-backend" }
```

```json
{ "local_path": "/home/alice/dev/my-backend" }
```

```json
{ "source": "github.com/jorge-menjivar/super-stt-whisper" }
```

`forge` is accepted alongside `repo_url` and means what it means on install: the
host in the URL picks the adapter when it is absent.

## Response

```json
{
  "backend": {
    "id": "mistral",
    "source": "github.com/jorge-menjivar/super-stt-mistral",
    "name": "Mistral",
    "version": "0.3.1",
    "kind": "wasm",
    "license": "Apache-2.0",
    "allowed_hosts": ["api.mistral.ai"],
    "online": true,
    "models": [{ "name": "Voxtral Mini", "role": "transcription", "supported_devices": ["none"] }],
    "secrets": [{ "name": "api_key", "label": "Mistral API key", "required": true }],
    "compatibility": { "compatible": true, "selected_asset": { "target": "", "accel": "wasm" } }
  },
  "warning": "unverified_source"
}
```

For a `subprocess` backend, the answer also has `runs_on`. For a folder whose
`build.json` lists `cuda` and `cpu`:

```jsonc
{
  "backend": { "kind": "subprocess" /* … */ },
  "warning": "unverified_source",
  "runs_on": ["cuda", "cpu"]
}
```

Status: `200 OK`.

`backend` is a `RegistryBackend`, field-identical to a
`/registry/backend/list` entry, so a client renders a preview with whatever it
renders a catalog entry with. `compatibility` is decided against this host
exactly as the listing decides it.

`warning` carries `unverified_source` for the custom-repo and local-import
routes, matching the install response. It is absent for a registry `source`.

`runs_on` names the frameworks the backend would run on once installed. For a
folder, it is what the folder's
[`build.json`](../../../backend/config.md#buildjson) lists. For a repository or
a registry `source`, it is the frameworks this machine can run a build of the
release on, best first. It is absent when there is nothing to name: a folder
with no `build.json`, a release with no build for this machine, a `wasm`
backend, or a daemon older than the field.

**An incompatible host is not an error here.** `/registry/backend/install`
answers `422 incompatible` because there is nothing it can do; a preview
answers `200` with `compatibility.compatible = false`, a `reason` and the
`cause` the [listing](backends.md) gives, because "this machine cannot run it"
is the most useful thing a preview can say and saying it needs the entry.

**Nothing is written.** No inflight marker, no background pipeline, nothing on
disk. Two calls in a row are the same as one, and a preview never conflicts
with an install already running for the same source.

## Why it exists

`/registry/backend/install` answers `202` as soon as it has chosen an asset,
which is *after* the point of no return. A person pasting a repository URL has
no other way to see what is in it before committing: the name, the version,
what it runs as, what it can reach, whether this machine can run it. The
Super Voice app calls this to fill the Install-manually drawer's preview, and
shows failures in the same panel.

## Failure modes

Bodies are shortened to the code, as on
[`install`](./install.md#failure-modes-synchronous): each also carries it as
`error_code`, with a `message`.

| Status | Cause |
|---|---|
| `400` | Body has zero or more than one of `source` / `repo_url` / `local_path`. Body: `{"error":"bad_request"}`. For Custom-repo, `repo_url` not a `<host>/<owner>/<repo>` reference: `{"error":"bad_repo_url"}`; no forge adapter serves its host and no `forge` was sent: `{"error":"unsupported_forge"}`. For Import-from-dir, `local_path` not an absolute path: `{"error":"bad_local_path"}`. |
| `404` | `source` not in the cached or refreshed index, or the repo has no published release, or `<local_path>` / its `backend.toml` / its entrypoint does not exist: `{"error":"not_found"}`. |
| `422` | `backend.toml` invalid: `{"error":"manifest_invalid"}` or `{"error":"manifest_too_large"}`; a folder's `build.json` cannot be used: `{"error":"manifest_invalid"}`; a declared asset is missing from the release: `{"error":"asset_missing"}`; the manifest's `source` is not the repo it was fetched from (identity spoofing): `{"error":"source_mismatch"}`. |
| `502` | Custom-repo: forge API unreachable. Body: `{"error":"forge_unavailable"}`. |
| `503` | Registry index unreachable and no cache. Body: `{"error":"registry_unavailable"}`. |

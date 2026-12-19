# POST /registry/backend/update

Re-runs the install pipeline if the registry's version is newer than the
installed version. No-op if already current.

## Auth

- **Required scope:** `settings`.
- `Authorization: Bearer <session_token>` is required.
- Tokens without the `settings` scope get `403 scope_denied`.

## Request

```json
{ "source": "github.com/jorge-menjivar/super-stt-whisper" }
```

## Response

```json
{
  "install_id": "ins_01HE5…",
  "from_version": "0.1.0",
  "to_version": "0.2.0",
  "noop": false
}
```

When `noop = true`, `install_id` is absent and `from_version == to_version`.

Progress events follow the same shape as `/registry/backend/install`.

## Failure modes

Bodies are shortened to the code, as on
[`install`](./install.md#failure-modes-synchronous): each also carries it as
`error_code`, with a `message`.

| Status | Cause |
|---|---|
| `404` | Source not installed, or not in the registry. |
| `409` | Update already in flight: `{"error":"update_in_progress"}`. The backend was installed from a folder, so an update would replace the user's own build: `{"error":"installed_from_folder"}`, whichever version is installed. Installing its `source` with [`install`](./install.md) replaces it. |

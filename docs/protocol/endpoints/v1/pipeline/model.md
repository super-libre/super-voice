# `/stt/pipeline/{stage}/model`

The model one [stage](./stage.md) is pointed at: read it, run it, stop it,
abandon a load still in flight, or re-instantiate it in place.

All of them are scoped to the stage in the path. The stages provision
independently, so one stage's cancel is not a licence to abandon another's
download, and a post-processor's reload leaves the transcription model alone.

Emptying the stage entirely — forgetting the backend along with the model — is
[`DELETE /stt/pipeline/{stage}`](./stage.md#delete-sttpipelinestage) instead. The
[auth](../pipeline.md#auth), the [model object](../pipeline.md#the-model-object)
and its [`device`](../pipeline.md#the-device-object) and
[`switch`](../pipeline.md#the-switch-object) sub-objects are described in the
family overview.

## `GET /stt/pipeline/{stage}/model`

What this stage is pointed at, whether it is running, the accelerator it runs
on, and the load still in flight.

```http
GET /stt/pipeline/1/model HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
```

**Response (200):**

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "status": "success",
  "model": {
    "stage":  1,
    "model":  "whisper-large-v3",
    "loaded": true,
    "state":  "loaded",
    "load_failure": null,
    "device": {
      "preference":     "gpu",
      "resolved_accel": "cuda"
    },
    "switch": null
  }
}
```

`model` is the **selection**, not the running instance: it survives an
[unload](#delete-sttpipelinestagemodel), so a client can offer to load the same
model again — onto another device, say — without the user picking it a second
time. `loaded` is what says whether it is up. Both stages answer this way; stage
1 collapsed the two into one bit until the stages were made to behave alike.

`state` says where that model stands, so a client need not work it out:

| `state`      | The model is                                                                                                                                         |
| ------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------- |
| `loaded`     | in memory and ready. `loaded` is true exactly then.                                                                                                  |
| `idle`       | out of memory, and the next request that needs it loads it: [idle unload](../settings/idle_unload.md) is on, and the stage is on with a model selected. What an idle unload leaves. |
| `not_loaded` | out of memory, and nothing loads it until a [load](#post-sttpipelinestagemodel): no model is selected, the stage is switched off, or idle unload is off. |

A client shows an `idle` stage with no `load_failure` as ready: a recording
starts capturing at once while the model loads, and only its transcript can wait
for the load.

`load_failure` says why the last load of that model failed, whoever asked for
it: a client, the daemon's start, or a request that needed the model. It is
`null` when there is no failure to report.

```json
"load_failure": {
  "model": "whisper-large-v3",
  "error": "backend stopped making progress: its load has not moved in 120 seconds (Building kernels)."
}
```

| Field   | Type   | Notes                                                                                   |
|---------|--------|-----------------------------------------------------------------------------------------|
| `model` | string | The model that did not load: the slot's `model`.                                        |
| `error` | string | Why, for a person to read. It can be several lines long, with the backend's last output. |

The daemon keeps it until the stage's next load starts, its model or backend
changes, or the model is unloaded. A restart forgets it. A load the user
cancelled is not a failure.

`state` does not say that a load failed. With
[idle unload](../settings/idle_unload.md) on, it is `idle`, because the next
request that needs the model tries to load it again. Otherwise it is `not_loaded`. So a
client checks `load_failure` before it shows an `idle` stage as ready.

A daemon older than the field leaves it out. Read that as `null`.

An empty slot reports `null` rather than omitting the keys:

```json
{ "stage": 2, "model": null, "loaded": false, "state": "not_loaded", "load_failure": null, "device": null, "switch": null }
```

**Errors:** `404 unknown_stage`, plus the auth errors below.

## `POST /stt/pipeline/{stage}/model`

Run a model in this stage.

**Request:**

```http
POST /stt/pipeline/2/model HTTP/1.1
Host: voice.local
Authorization: Bearer …64hex…
Content-Type: application/json

{ "model": "textclean" }
```

| Field    | Type   | Required | Notes                                                                    |
|----------|--------|----------|--------------------------------------------------------------------------|
| `model`  | string | yes      | A model its backend declares with this stage's `role`                    |
| `source` | string | no       | Repo id of the serving backend. Omitted resolves to the backend selected for this stage. |

The model loads on its own [device](./device.md#get-sttpipelinestagemodelmodeldevice), which
is not part of this request: set it first, and it is remembered for every
later load of that model. Changing the device of a model that is **already
running** does not need this endpoint at all — `POST` the new device and the
daemon reloads it in place.

Stage 1 answers `202 Accepted` and switches asynchronously, reporting
progress on [`/events`](../events.md); stage 2 answers `200` once the load has
been attempted. A stage-2 load failure still succeeds — the reason is appended
to `message` — because post-processing degrades to passing text through rather
than costing the user their words.

Every stage records the model as its selection before loading it. A load that
fails leaves that model selected and not loaded, rather than the model it
replaced, and publishes `ready` with `model_loaded: false` and `load_failure`:
the next start loads it again, and with
[idle unload](../settings/idle_unload.md) on, so does the next request that
needs it.

**Errors:**

| HTTP | `error_code`             | Meaning                                                              |
|------|--------------------------|----------------------------------------------------------------------|
| 404  | `unknown_stage`          | No such position in the pipeline                                     |
| 400  | `invalid_value`          | `model` missing or empty. To stop a stage, use `DELETE`.             |
| 400  | `invalid_model`          | No installed backend serves `(model, source)`, or its role does not match this stage |
| 400  | `invalid_backend`        | `source` omitted and no backend is selected for this stage           |
| 409  | `recording_in_progress`  | A recording is in flight                                             |
| 401  | `invalid_session`        | Token unknown / expired / `exe_changed`                              |
| 403  | `scope_denied`           | Token lacks the `settings` scope                                     |

## `DELETE /stt/pipeline/{stage}/model`

Stop this stage, **keeping its backend selected and the model it was pointed
at**, so restarting it is one `POST` with no arguments to re-derive. No-op when
the stage is not running.

The stage reads back as `enabled: false` with `model` unchanged and
`loaded: false`. Every stage behaves this way; stage 1 used to erase its
selection here, because without an `enabled` flag that was the only way to stop
a restart reloading what had just been stopped.

Forgetting the model as well is
[`DELETE /stt/pipeline/{stage}`](./stage.md#delete-sttpipelinestage), which drops the
backend with it.

**Errors:** `404 unknown_stage`, `409 recording_in_progress`, plus the auth
errors above.

## `POST /stt/pipeline/{stage}/model/cancel`

Abandon the load **this stage** has in flight, including the download feeding
it. Every stage implements it: a post-processor downloads its weights like any
other model.

Scoped to the stage that asked. A stage with nothing of its own in flight
answers `409` even while another stage is downloading — that load is not this
one's to abandon.

**Errors:** `409 no_switch_in_progress` when this stage has no load in progress,
`404 unknown_stage`, plus the auth errors above.

## `POST /stt/pipeline/{stage}/model/reload`

Re-instantiate this stage's model in place, picking up changed
[secrets and options](../backends.md) without a manual stop/start. A stage with
nothing loaded answers `200` and does nothing.

Rarely needed by hand: writing a
[backend option or secret](../backends/options.md) already reloads every stage
running a model from that backend, so the new value takes effect immediately.

**Errors:** `404 unknown_stage`, `409 recording_in_progress`, plus the auth
errors above.

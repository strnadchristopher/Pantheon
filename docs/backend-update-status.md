# Backend update status

One payload tells every client (desktop, iOS) that the backend is being switched to a new release, and
which step it is on. It stays readable while the gateway process is down.

Contract version: `schema: 1`.

## Reading it

`GET <backend address>/api/backend-update`

- Same scheme, host and port the client already uses for `/api/status` and `/api/ws`. There is no second address.
- No sign-in, cookie or ticket. The payload has no chat titles, paths, logs or secrets.
- `200` with JSON, `Cache-Control: no-store`. Use a 3 second timeout.
- Poll only; there is no push event. The gateway that would push it is the process being replaced.

| Client is | Poll every |
|---|---|
| connected, last state `idle` | 5 s |
| last state is active, or the connection is down | 1 s |
| in the background (iOS) | don't; read once on foreground |

## Who answers

The updater writes one file, `update-status.json`, in the release store. Everything that answers reads that file
through the same code, so there is one source of truth.

On Noah, clients reach the backend through nginx, which passes everything to a listener inside the gateway
process. nginx itself stays up during an update. So one exact path goes elsewhere:

| Path | nginx sends it to | During the restart |
|---|---|---|
| `/api/backend-update` | `hermes-update-status.service`, a small user service on loopback, outside every release | keeps answering |
| everything else | the gateway | `502` until the new gateway is up |

An update never restarts the status service. It answers before, during and after, including when the gateway has crashed
with no update running (`idle`).

The gateway and the dashboard also serve the same path themselves. That covers an address with no proxy in front,
where the hold rule below bridges the restart.

## Payload

```json
{
  "schema": 1,
  "state": "running",
  "run_id": "1798279090123456789",
  "step": "stopping",
  "step_label": "Stopping the backend",
  "step_index": 3,
  "step_total": 5,
  "progress": 0.4,
  "detail": null,
  "target": "fba37f171ec11f83ffde4b86c525e651036e896c",
  "previous": "eb9ed75487788e3d650dccd8e45b7c98b20f94a2",
  "started_at": 1798279090.1,
  "step_started_at": 1798279130.4,
  "updated_at": 1798279130.4,
  "finished_at": null,
  "error": null,
  "forced": false,
  "threads_stopped": null,
  "threads_continued": null,
  "hold_s": 30,
  "now": 1798279141.0
}
```

When `state` is `idle`, only `schema`, `state` and `now` are promised.

| Field | Meaning |
|---|---|
| `state` | see States |
| `run_id` | opaque string, one per update attempt. Key a dismissal on it |
| `step`, `step_label` | the updater's current step: stable id, and the text to show |
| `step_index`, `step_total` | 1-based position. `step_index` is `null` while `restoring` |
| `progress` | 0 to 1: finished steps over total. It moves only when a step finishes. `1` on `succeeded`. Keeps its last value otherwise |
| `detail` | optional short extra, such as `3 chats still running`. May be `null` |
| `target`, `previous` | release ids: a 40 character commit, or a Stable build such as `20261211.0715-bbbbbbbbbbbb` |
| `*_at`, `now` | Unix seconds on the server clock. Compute ages as `now - x_at`, never with the device clock |
| `error` | `null`, or `{"code", "message"}`. `message` is plain text that is safe to show |
| `forced` | `true` for a Force update: running threads were stopped and are continued afterwards |
| `threads_stopped`, `threads_continued` | Force update only: how many threads it stopped, and how many the backend continued. `null` until known |
| `hold_s` | how long to keep the last active payload when nobody answers |

### Steps

| # | `step` | `step_label` | Ends when |
|---|---|---|---|
| 1 | `waiting` | Waiting for chats to finish | no chat has a live turn, or after 5 minutes, every running chat is between two steps and can continue on the new version. Can take up to an hour |
| 2 | `checking` | Checking the new version | the release proves it can run today's config |
| 3 | `stopping` | Stopping the backend | the old gateway has exited |
| 4 | `starting` | Starting the new version | both services answer their health checks |
| 5 | `verifying` | Making sure it works | the running build is confirmed |
| none | `restoring` | Restoring the previous version | the old release is healthy again |

Steps never go backwards, but an update may skip one (a switch that does not wait starts at `checking`). `step_total` stays 5.

Downloading and building a release is not reported here. It happens in the background after every merge, stops
nothing, and may never be activated.

### States

| `state` | Meaning | Active | Show |
|---|---|---|---|
| `idle` | no update | no | nothing |
| `running` | moving through the steps | yes | bar, progress, `step_label` |
| `restoring` | the new version failed and the old one is being put back. `error` is set | yes | bar, `step_label` |
| `stalled` | the updater is alive but its step is past its time limit. Can return to `running` | yes | bar in a warning state: "Backend update stalled", `step_label` |
| `succeeded` | the new backend is ready | no | clear the bar |
| `failed` | it ended without switching. `error` is set | no | "Backend update failed", `error.message`, dismissible |

The server works out `stalled`; clients do not time steps. An updater that dies is reported as `failed` with
`updater_died`. A `succeeded` or `failed` result is served for 10 minutes after `finished_at`, then becomes `idle`.

### Error codes

| `code` | Meaning |
|---|---|
| `protected` | Force update: a release, migration or install did not finish in time; nothing was changed |
| `busy_timeout` | chats never went idle; nothing was changed |
| `incompatible` | the new version cannot run the current config; nothing was changed |
| `unhealthy` | the new version did not come up healthy; see `message` for whether the old one was restored |
| `restore_failed` | the old version did not come back either; needs a person |
| `updater_died` | the updater stopped before finishing |
| `step_timeout` | set with `stalled` |
| `failed` | anything else |

## Force update

`POST /api/hermes/fork-runtime/update` with `"force": true` (signed in, like the rest of that API). It is the
same update without the wait, and it reports through the same payload.

1. `waiting` only appears while a running thread is inside a release, migration or system install. That step gets
   10 minutes to finish. After that the update fails with `protected` and nothing was stopped.
2. Every running thread is written to `force-updates/<run_id>.json` in the release store, then stopped.
3. The new version must run the expected commit and answer a real client. Otherwise the previous version is put
   back, and must pass the same client check.
4. The backend that ends up running continues each stopped thread once, with a short note. A continued thread is
   running, not waiting for anyone.

The signed-in `GET /api/hermes/fork-runtime/check` carries the names in its `job`: `holding` (the threads holding
the update, while it waits) and `result` (`previous`, `rolled_back`, `continued`, `finished`, `not_continued`,
`routines_stopped`). They never appear in the public payload.

Clients reconnect exactly as for any other update.

## Restart, or switch to the newest staged build

One action covers both. Signed in, like the rest of the API.

`POST /api/hermes/fork-runtime/restart` with `{"latest": true}`

| Field | Meaning |
|---|---|
| `ok` | `false`: nothing was stopped; show `message` |
| `action` | `switch`: it moves to a newer staged build. `restart`: the same build again |
| `before` | the commit running now |
| `build` | the build it comes back on |
| `message` | why it was refused, when `ok` is `false` |

`{"latest": false}` always restarts the same build. Both restart at once: running threads are cut and continued.

- Offer it only when `GET /api/hermes/fork-runtime/check` has `can_restart: true`. Older backends lack the route.
- That check's `staged` is the newest staged build, or `null` when it is the one running. Use it with
  `running_commit` to name both builds in the question: "Restart and switch from 84cd0d2 to ec4ceed?"
- After `switch`, follow the payload above. The check's `job.result` names the threads that continued.
- After `restart` there is no update payload. Wait for the reconnect, read the check again, and show `before` and
  the new `running_commit`.

In a terminal the same action is `pantheon gateway restart` (same build) and `pantheon gateway restart --latest`.
Both print the build before and after. An agent may run only the first form, on its own, in its own chat.

## Client rules

Keep the last payload and when it arrived on the device's monotonic clock.

1. `200` with `schema` present: it replaces whatever was held. Always trust it over local guesses. With the
   socket down, an active state means **update in progress** and `idle` means **the gateway is just down**.
2. No answer (refused, timeout, `502`, `503`, `504`, or a body that is not this JSON):
   - **Last payload was active: still an update.** Keep showing it for `hold_s` seconds after it
     arrived. After that drop it and show the ordinary disconnected state: the device has probably lost its network.
   - **Last payload was not active, or there is none:** show the ordinary disconnected state. Never infer an update from a dropped connection.
3. `401`, `403` or `404`: an older backend without this contract. Drop any held payload and show nothing.
   Check again after the next reconnect.
4. `succeeded`: clear the bar. If the socket is still redialling, that is the ordinary reconnecting state.
5. `failed`: show it until dismissed or the server returns `idle`. Remember the dismissed `run_id`.

A client opened in the middle of an update gets the current step from its first read.

## Compatibility

- New fields may be added without changing `schema`. Ignore fields you do not know.
- Treat a missing optional field as `null`. If `hold_s` is missing use 30.
- For an unknown `step`, show `step_label`. For an unknown `error.code`, show `error.message`.
- For an unknown `state`, or a `schema` above the one you support, show nothing.

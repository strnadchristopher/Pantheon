# Usage hold contract: a chat stopped by a spent subscription

When a chat stops because its subscription ran out of usage, the gateway opens a **usage hold** on that
chat. Clients (GPUI, iOS) draw the hold as a card beside the text box and send the person's choice. The
text box stays and stays usable: a person can always type and send. Everything else runs in the gateway:
finding the options, switching, compacting, the fallback chat, waiting for the reset and continuing the work.

Status: contract settled 2026-12-26 (v1). The gateway and GPUI parts are being built against it on
`feat/usage-hold`. After this, v1 only gains optional fields.

Amended 2026-12-29: the card no longer replaces the text box. Messages typed during a hold are kept and sent
after it (section 3). No wire field changed.

Amended 2026-12-30: waiting messages follow how the hold ended. After a dismiss nothing is sent by itself,
and nothing leaves by itself on a paid login (section 3). No wire field changed.

**Client rules in short**

1. Draw what the hold says. Run no timer that acts, never retry, never send a "continue" message.
2. Replace the local hold with any hold for the same chat that has a higher `revision`.
3. Ignore fields, options, phases and states you do not know.
4. Keep the text box in every state. A message sent during a hold is kept on the device and marked as
   waiting. Do not send it into the held chat while the hold is open.

## 1. Feature check

`gateway.ready` lists `usage_hold` in `features`. Without it, see section 8.

## 2. The hold

All times are epoch seconds (float). A field marked `null` may be null; clients treat a missing one as null.

| Field | Type | Meaning |
|---|---|---|
| `hold_id` | string | Identity of this stop. A later stop in the same chat has a new id. |
| `session_id` | string | The chat it belongs to. |
| `revision` | int | Rises with every change, and across holds of the same chat. Used only for ordering. |
| `state` | `offered` \| `waiting` \| `switching` \| `resolved` | See section 3. |
| `reason` | `usage_limit` | Why it opened. |
| `sentence` | string | One plain sentence, ready to show: `Claude Max ran out of usage.` |
| `exhausted` | object | `{route, label, model, model_label}` of the spent subscription. |
| `resets_at` | float, null | When usage comes back, if the provider or the usage reading said so. |
| `opened_at` | float | |
| `options` | list | What can be chosen now, in display order. Empty in `switching` and `resolved`. |
| `selection` | object, null | The current choice: `{option_id, kind, route, label, model, model_label, chosen_at}`. |
| `phase` | `compacting` \| `starting` \| `new_chat`, null | Progress while `switching`. |
| `error` | string, null | A sentence when the last switch could not start. The hold is `offered` again. |
| `resolution` | object, null | Set once, when `resolved`. See below. |

An option:

| Field | Type | Meaning |
|---|---|---|
| `id` | string | Opaque. Send it back as is. |
| `kind` | `switch` \| `wait` | |
| `label` | string | Button text: `Claude 1`, `OpenAI`, `Wait for reset`. |
| `route`, `model`, `model_label` | string, null | `switch` only. Show `model_label` for OpenAI (`6.3 Astra`). |
| `remaining_pct` | float, null | `switch` only. Usage left, 0 to 100. Null means unreadable: show `unknown`, never a guess. |
| `resets_at` | float, null | `wait` only. Null: show the button without a time. |

Claude subscriptions keep the chat's model. A subscription known to be spent, or known to refuse the model,
is not listed. `wait` is always listed while `offered`, so the card has a button even when nothing else has usage.

Compacting and the fallback chat are **not options**. The gateway does them as part of `switch`, and
`phase` and `resolution` report them.

`resolution`:

| Field | Type | Meaning |
|---|---|---|
| `outcome` | `continued` \| `continued_in_new_chat` \| `superseded` \| `dismissed` | |
| `resolved_by` | `choice` \| `reset` \| `new_message` \| `model_change` \| `dismiss` | What ended it. |
| `resolved_at` | float | |
| `route`, `model`, `model_label` | string, null | What the work continued on. |
| `continued_session_id` | string, null | The new chat, for `continued_in_new_chat` only. |

### Example

```json
{
  "hold_id": "uh_3f9c", "session_id": "local-1234", "revision": 4, "state": "offered",
  "reason": "usage_limit", "sentence": "Claude Max ran out of usage.",
  "exhausted": {"route": "claude-max", "label": "Claude Max", "model": "claude-opus-5-6[1m]", "model_label": "Opus 5.6"},
  "resets_at": 1798272000.0, "opened_at": 1798268412.5,
  "options": [
    {"id": "switch:claude-1", "kind": "switch", "label": "Claude 1", "route": "claude-1",
     "model": "claude-opus-5-6[1m]", "model_label": "Opus 5.6", "remaining_pct": 64.0},
    {"id": "switch:fork-openai", "kind": "switch", "label": "OpenAI", "route": "fork-openai",
     "model": "<resolved by the gateway>", "model_label": "6.3 Astra", "remaining_pct": null},
    {"id": "wait", "kind": "wait", "label": "Wait for reset", "resets_at": 1798272000.0}
  ],
  "selection": null, "phase": null, "error": null, "resolution": null
}
```

## 3. States

```
offered ──wait──▶ waiting ──switch──▶ switching ──▶ resolved
   │                 └────────reset────────────────────▲ ▲
   ├──switch──▶ switching ──could not start──▶ offered   │
   └──reset, new message, model change, dismiss──────────┘
```

| State | Client shows |
|---|---|
| `offered` | The card with its options, beside the text box. The text box keeps its draft and accepts messages. |
| `waiting` | The card reduced to "Waiting for Claude Max to reset" and the time, beside the text box. The `switch` options are still listed, so the person can change their mind. |
| `switching` | The card as a progress line: `Switching to Claude 1`. No buttons. The text box still accepts messages. |
| `resolved` | No card. The waiting messages follow the outcome (below): sent in the order they were typed, or kept in the chat with Send and Edit. For `continued_in_new_chat`, a link to `continued_session_id`, and the waiting messages go there. |

- `offered` continues by itself at the reset, exactly like `waiting`. Choosing Wait records the choice and quiets the card.
- With no known reset time, the gateway watches the subscription's usage reading and continues when it shows usage again.
- Holds are stored. They survive a closed app and a gateway restart, including one in the middle of `switching`.
- Messages already queued behind the stopped turn wait, and run after the continuation.
- A new message sent into a held chat (an older app, an outbox replay) or a model picked by hand ends the hold as `superseded`. The gateway then does not continue by itself.

### Messages typed during a hold

The gateway ends a hold when a message arrives in its chat (the rule above). So a client that follows this
contract never sends one while the hold is open:

- The message is accepted at once, shown in the chat marked as waiting, and kept on the device. It survives
  a closed app. The person can still edit or remove it.
- It is not a choice. It does not end the hold, and the hold must never resolve as `superseded` because of it.
- When the hold becomes `resolved`, the outcome decides what happens to them:

  | `outcome` | Waiting messages |
  |---|---|
  | `continued`, `superseded` | Sent to the chat, in the order they were typed. |
  | `continued_in_new_chat` | Sent to `continued_session_id`, where the work continued, in the order they were typed. Two kinds stay in the old chat with Send and Edit: a message already tried in the old chat, and a Conclave message. |
  | `dismissed` | Not sent. They stay in the chat with Send and Edit. |
  | Unknown, or no record of how it ended | Not sent. They stay in the chat with Send and Edit. |

- Sent messages each carry their own `request_id`, reused on retry. They run after the continuation and after
  anything the gateway had already queued behind the stopped turn.
- A waiting message never leaves by itself on a paid login. If `resolution.route` is not a subscription, the
  messages stay with Send and Edit. Right before each one is sent, the client reads the chat's login
  (`session.info`, `provider`): no answer, it keeps waiting; not a subscription, it stays with Send and Edit.
- The client stores its decision for each message before it sends any, so a relaunch cannot send one twice.
- A hold that ended while the client was away: `usage_hold.get` says how (section 5). No answer: the messages
  keep waiting.
- An outbox replay follows the same rule: read `usage_hold` from `session.resume` first, and keep the outbox
  waiting while a hold is open.
- If a sent message stops on the limit again, that is a new hold. The messages behind it wait again.

In v1 the waiting messages live only on the device that typed them. A hold that resolves while that app is
closed is settled when the app next opens, by the same rules.

## 4. Event: `usage_hold.changed`

One event announces start, change and clear. It goes to every client attached to the chat, through the
chat's normal ordered and replayed event stream.

```json
{"type": "usage_hold.changed", "session_id": "local-1234", "payload": {"hold": { "...": "the full hold" }}}
```

- **Start**: a `hold_id` the client has not seen, `state: offered`.
- **Change**: the same `hold_id` with a higher `revision` (percentages, choice, phase, error).
- **Clear**: `state: resolved`. This is what clears the card on every other client.

The payload is always the whole hold, never a patch.

The failed turn that opened the hold carries `error_surface.usage_hold_id`. When that field is present, do
not show the older "Try again with ..." offer for the turn. Do not use `error_surface.kind` to decide:
real usage stops arrive as `rate_limited`, and `subscription_exhausted` also covers plans that never
include the model.

## 5. Connecting late

- `session.resume` returns `usage_hold`: the open hold, or null. Null means no card, so drop any local one.
- `usage_hold.get {session_id}` returns `{hold}`: the open hold, else the latest resolved one, else null. Use it to learn how a hold ended while the client was away.

Neither depends on having seen the event.

## 6. Making a choice: `usage_hold.choose`

| Param | Type | Meaning |
|---|---|---|
| `session_id` | string | |
| `hold_id` | string | The hold on screen. |
| `option_id` | string | An option's `id`, or the fixed value `dismiss`. |
| `expected_state` | `offered` \| `waiting` | The state on screen when the person tapped. |
| `request_id` | string | One UUID per tap. Reuse it for every retry of that tap. |

`dismiss` ends the hold without continuing and removes the card. Waiting messages are not sent: they stay in the chat with Send and Edit (section 3). It is accepted in `offered` and `waiting`.

The result is `{outcome, hold}`, and `hold` is always the hold as it is now. Draw it, whatever the outcome.

| `outcome` | Meaning | Client does |
|---|---|---|
| `accepted` | This tap won, or it is a retry of the tap that won. | Draw `hold`. |
| `already_chosen` | Someone chose first and the hold is still open (`waiting` or `switching`). | Draw `hold`. No error. |
| `already_resolved` | The hold has ended: another client, or the reset. | Draw `hold`, which clears the card. No error. |
| `option_unavailable` | That option is gone, for example its usage ran out. Nothing changed. | Draw the fresh options. |

The reply comes after the choice is stored and before the work is done. Progress arrives as events. After a
timeout or a dropped socket, send the same request again.

Refusals use the normal error shape: `invalid_params`, `permission_denied` (needs `session:submit`), and
`not_found` for a `hold_id` this chat never had or one older than 7 days. On `not_found`, call `usage_hold.get`.

## 7. Exactly once

- **First choice wins.** The gateway accepts a choice only if the hold is still in `expected_state`. Two clients tapping together get one `accepted` and one `already_chosen` or `already_resolved`.
- **Changing your mind is deliberate.** A switch from `waiting` is accepted only from a client that was already showing `waiting`. A tap on a stale `offered` card cannot override someone's Wait.
- **One continuation per hold.** A choice and a reset claim the hold with the same stored compare-and-set, so only one gets it. The continuation is admitted under an id derived from `hold_id`, so a crash and re-run finds the same admission and does not add a second.
- **Clients are not involved.** The reset continues the work once with no client attached or with several.

What `switch` does, in order: store the choice, switch the chat's model, compact it, then continue. If
compaction fails, the gateway opens a new chat on the chosen subscription and model with a message to
continue the work, linked to the original (`continued_in_new_chat`). If the switch cannot start at all, the
hold goes back to `offered` with `error` set, and nothing has run.

If the continued work hits a limit again, that is a new hold with a new `hold_id`.

## 8. Older gateways and older apps

| Case | Behaviour |
|---|---|
| New app, gateway without `usage_hold` | No event, no `usage_hold` field. Keep today's failed-turn card and `prompt.retry_with`. Do not call `usage_hold.*` and do not imitate the hold on the client. |
| Older app, new gateway | It ignores the event and shows today's card. Its `prompt.retry_with` counts as a choice on the open hold. If the hold is already claimed, it is refused with `stale_generation` and nothing runs twice. |
| The gateway changes under a connected app | `gateway.ready` is read again on every connection. If `usage_hold` is gone, drop the card. The client cannot tell how the hold ended, so the waiting messages are not sent: they stay in the chat with Send and Edit. |

## 9. When a hold opens

It opens when the last turn of a chat a person uses ended on a real usage limit of its subscription. That is
a usage window that is spent, or a provider limit that names a reset time. It opens only after the existing
retries and fallbacks have given up.

It does not open for short rate limits with no reset time, overloads, network errors, signed-out accounts,
a plan that never includes the model, cron runs or delegated workers.

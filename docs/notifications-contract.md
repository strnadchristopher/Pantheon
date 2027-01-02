# Notifications contract: Needs You and Done

The gateway decides whether the person is notified and what the notification says. Clients (GPUI, iOS)
show exactly what it sends, on every device, and send answers back. There are two kinds and no others:

- `Needs You: {session name}` with a very short ask.
- `Ready for Review: {session name}` when everything the person asked for in one go is finished (kind `done`).

Status: v1, settled 2026-12-26. After this, v1 only gains optional fields.

**Client rules in short**

1. Notify only for a `notification.changed` with `state: open`, or its Apple push. Never for a finished turn, a message, `routines.needs_you`, `home.attention.changed`, or anything else.
2. Show `title` and `body` as sent. Do not build, shorten or add text.
3. The `id` is the notification's identity on the device. The same `id` never alerts twice.
4. `state: cleared` removes it from the screen and the notification center.
5. Ignore fields you do not know. Do not notify for a `kind` you do not know.

## 1. Feature check

`gateway.ready` lists `notifications` in `features`. Without it, the client shows no notifications about sessions.

## 2. The notification

Times are epoch seconds (float).

| Field | Type | Meaning |
|---|---|---|
| `id` | string | Opaque, at most 64 bytes. One event, one id, on every device and across gateway restarts. |
| `kind` | `needs_you` \| `done` | |
| `session_id` | string, null | The chat to open. |
| `routine_id` | string, null | Set for a routine. Open the routine when `session_id` is null. |
| `session_name` | string | At most 60 characters. |
| `title` | string | `Needs You: {session_name}` or `Ready for Review: {session_name}`. |
| `body` | string | Always whole sentences. A Done body is at most 140 characters. A Needs You body is the ask itself, complete, up to 600 characters: let it wrap. |
| `answers` | list | Empty, or exactly `[{"id": "yes", "label": "Yes"}, {"id": "no", "label": "No"}]`. |
| `created_at` | float | |
| `state` | `open` \| `cleared` | A cleared notification never opens again. |
| `cleared_reason` | string, null | `answered`, `opened`, `dismissed`, `resolved`, `expired` or `superseded`. |

```json
{
  "id": "n_5f0c2b7a91d34e88", "kind": "needs_you", "session_id": "local-1234", "routine_id": null,
  "session_name": "Usage hold", "title": "Needs You: Usage hold",
  "body": "Merge PR #131 into beta?",
  "answers": [{"id": "yes", "label": "Yes"}, {"id": "no", "label": "No"}],
  "created_at": 1798281200.0, "state": "open", "cleared_reason": null
}
```

A session has at most one open notification. A newer one clears the older as `superseded`.

## 3. Event: `notification.changed`

```json
{"type": "notification.changed", "session_id": "", "payload": {"notification": {"...": "the full notification"}}}
```

Sent to every connected client of the profile, attached to the chat or not. It is always the whole
notification. `state: open` means show it. `state: cleared` means remove it.

## 4. Showing it

**Desktop.** Pantheon window focused: a toast at the bottom right. Not focused: a real OS notification.
Several windows of one app are one device and show it once. If that chat is already on screen in the focused
window, show nothing and call `notifications.clear` with `opened`. A toast that times out is not a clear.

**iPhone.** `push.register` answering `registered: true` means the gateway alerts this phone through Apple.
Then the app does not post its own notification for the event, or he gets two. With `registered: false`, post a
local one from the event, using `id` as the request identifier.

The Apple push:

```json
{
  "aps": {"alert": {"title": "Needs You: Usage hold", "body": "Merge PR #131 into beta?"}, "sound": "default",
          "thread-id": "local-1234", "category": "needs_you_yes_no"},
  "notification": {"...": "the full notification"}
}
```

- `category` is `needs_you_yes_no` when there are answers, else `needs_you` or `done`. Action identifiers are `yes` and `no`.
- `apns-collapse-id` is the `id`.
- A routine also carries the older top-level `routine: "<id>"`.
- A yes can approve a command, so the action should require an unlocked phone (`authenticationRequired`).

## 5. Answering: `notifications.answer`

| Param | Type | Meaning |
|---|---|---|
| `id` | string | The notification. |
| `answer` | `yes` \| `no` | |
| `request_id` | string | One UUID per tap. Reuse it for every retry of that tap. |

The client never sends a session, prompt or generation. The gateway stored the exact pending question with the
notification and answers only that one.

The result is `{outcome, message, notification}`. `message` is one sentence, ready to show. `notification` is
null only for an id the gateway no longer has.

| `outcome` | Meaning | Client does |
|---|---|---|
| `accepted` | The answer reached its question, or this is a retry of the tap that did. | Remove it. |
| `already_answered` | It was answered first, on another device or in the chat. **Nothing was done.** | Remove it and show `message`. |
| `expired` | The question is no longer waiting: timed out, replaced, stopped, or unknown. **Nothing was done.** | Remove it and show `message`. |

First answer wins. The answer is stored before the reply, so after a timeout or a dropped socket send the same
request again. If the gateway cannot be reached, say that the answer was not sent. A late retry is safe, because
a question that has moved on returns `expired`.

Refusals use the normal error shape: `invalid_params` (also for an answer the notification does not offer) and
`permission_denied`.

## 6. Clearing: `notifications.clear`

`{ids: [string], reason: "opened" | "dismissed"}` returns `{cleared: int}`. At most 200 ids. Unknown and already
cleared ids are skipped, so repeating is safe.

Call it when he opens the notification or its chat (`opened`), or swipes it away or closes the toast by hand
(`dismissed`). Clearing answers nothing: the chat still waits, and Oracle's Needs You list still shows it.

The gateway clears by itself when the question is answered anywhere (`answered`), the wait ends another way
(`resolved`), a newer one replaces it (`superseded`), or it gets old (`expired`: 24 hours for Done, 7 days for Needs You).

**Every clear reaches every device**, whoever caused it: connected clients get `notification.changed` with
`state: cleared`, and phones also get a silent push:

```json
{"aps": {"content-available": 1}, "notification_cleared": ["n_5f0c2b7a91d34e88"]}
```

Apple may delay or drop silent pushes, so section 7 is the guarantee.

## 7. Connecting late: `notifications.list`

`{}` returns `{notifications: [...]}`, every open one, newest first. Call it after every connect and when the app comes
to the front.

- Remove any delivered session notification whose `id` is not in the list.
- Show one this device never showed only if `created_at` is within the last 10 minutes. Older ones are already in Oracle's Needs You list.

## 8. What notifies

| Event | Result |
|---|---|
| A turn ends, a message arrives, a worker or subagent reports | Nothing |
| Everything he asked for in one project request is finished (every thread its manager started for it) | One Done, in the main agent's words, or nothing when it says it is not worth telling |
| One thread of a request finishes while others still work | Nothing |
| A board task he started himself, or an Oracle assignment, is finished | One Done |
| A chat waits on an approval or a question | One Needs You |
| A finished turn leaves something only he can decide | One Needs You |
| A routine fails and is being investigated or repaired | Nothing |
| A routine could not be repaired, or asks for something only he can do | One Needs You |
| He moved the card to Done himself | Nothing |

For a finished turn, Oracle reads only that turn's last reply, never a session's history, and decides whether it
notifies and with what words.

`routines.needs_you` is still sent for refreshing the Routines view. It is not a notification.

## 9. Why not the usage hold or `home.attention.answer`

`usage_hold.*` has the same rules (whole record, first choice wins, one clearing event), and this contract follows
them. Its records live in one chat's event stream, though, and a notification must reach a phone that has no chat
open. `home.attention.answer` needs an execution generation, and it only covers questions parked in a running turn.
`notifications.answer` uses the same controls underneath and also covers a question that ended a turn.

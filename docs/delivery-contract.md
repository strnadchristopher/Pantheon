# Delivery contract: send, steer, reconnect, resync

The gateway, the GPUI desktop app and the iOS app all follow this. Every change here is additive or
negotiated through `runtime.describe` capabilities, so an installed app that predates it keeps working.

**The promise.** Once a client shows a message as sent or waiting, it reaches the chat exactly once in the
transcript whenever client and gateway are both online, across dropped sockets, slow replies, gateway
restarts and a backend switch. The cases that fall outside it are listed at the end.

## 1. Identity

- The client makes one id per message or steer when the person presses send: `submission_id`
  (`prompt.submit` also accepts it as `input_id`). A UUID, never reused for different content.
- The client saves the message to disk with its id **before** the first attempt.
- Every retry sends the same id and the same text and attachments. The same id with different content is
  refused with `admission_conflict`.
- The gateway keeps ids for 7 days (`RETRY_HORIZON_S`). An exact retry returns the original receipt.

## 2. Acknowledgement

- A message is acknowledged only by a reply carrying its `admission_id`, or by an event or snapshot that
  names its id. The gateway answers after the durable write, never before it.
- A socket write, a timeout or a closed socket says nothing about delivery. The client keeps the message
  and retries.
- After an acknowledgement the gateway owns the message and the client removes it from its outbox.

## 3. Sending: `prompt.submit`

Already durable (`durable-admission-v1`). A retry sets `outbox_replay: true` when the gateway lists
`outbox-replay-v1`, so a resend never releases a turn that was paused for review.

## 4. Steering: `session.steer` (`durable-steer-v1`)

When the gateway lists `durable-steer-v1`, the client sends `submission_id` with every steer. The gateway:

1. saves the steer as a queued message under that id;
2. hands it to the running turn if that turn can take it;
3. otherwise leaves it queued, and it runs as the next turn.

The reply keeps the existing fields (`status: "queued"`, `text`, `execution_generation`) and adds
`admission_id` and `disposition`: `"steered"` or `"next_turn"`. Both mean accepted.

- `execution_generation` is a hint. A stale one never refuses an identified steer: it joins the turn running
  now, or is the next turn when none is. In the reply, the receipt and the pending row, `execution_generation`
  names the joined turn; a message that went back to the queue has none until it runs. One sent before the
  turn's agent exists reads `queued` with none, and its pending row shows the number once it joins.
- `prompt.submit` joins the running turn the same way, so a client does not have to name one. Its receipt then
  reads `started`. `queued: true` still waits for its own turn.
- Pictures join with their text, up to 20 in one turn; a message that would pass that is the next turn. Audio
  and video make the whole message the next turn.
- A main-chat message joins a running Conclave turn too, and from there the turn belongs to the main chat. Every
  client is told by a pending row with `audience: "main"` and `steering: true`. A Conclave message never joins a
  main-chat turn.
- A person's message that misses the turn runs before queued automation, in the order sent.
- A person's message moves the turn's running terminal command to the background. The command keeps running,
  and its exit code and output are delivered when it ends.
- A steer the turn never read goes back to its place in the queue when the turn ends.
- After a hard kill, a steer handed to the lost turn is checked against the saved transcript by id. If it
  is there it settles as `steered`; if not, it is queued again. If that turn is then closed as lost, its notice
  names the steer too (section 8).
- A steer without `submission_id`, or to a gateway without the capability, keeps the old behaviour:
  held in memory, not safe to retry. On such a gateway a client that must not lose the text sends it with
  `prompt.submit` instead.

`session.redirect` and `subagent.steer` are not covered by this version.

## 5. What to do with a failure

| Result | Client does |
| --- | --- |
| Socket closed, timeout, no reply | Keep, reconnect, resend the same id |
| `runtime_draining`, `storage_unavailable`, `queue_full` | Keep, retry the same id with backoff |
| Not attached on this connection | `session.resume`, then resend the same id |
| `admission_conflict`, `invalid_params`, `permission_denied`, `not_found` | Stop, show it with Retry and Edit |

- Retries never run out while the failure is a retryable one. Backoff is 1, 2, 4, 8, then 15 seconds, with
  jitter, and restarts at once when the connection or the network returns.
- One chat's messages go in order. A message that needs the person does not block other chats.
- A failure notice belongs to its message. It clears when that message is acknowledged, retried or edited.

## 6. Connection states

Both clients use these names, and the interface reads only these.

| State | Meaning | Send button |
| --- | --- | --- |
| `online` | Attached, replies arriving | Sends |
| `slow` | Socket open, a ping has gone unanswered for 5 s | Sends; shown as sending |
| `reconnecting` | No usable socket, dialling | Saves as waiting |
| `offline` | The device reports no network | Saves as waiting |

- **A slow gateway is not a dead one.** In `slow`, the client keeps the socket and dials a second one
  beside it. The first to answer wins, and only then is the other closed. The old socket is dropped
  without a replacement only after 60 seconds of silence or a socket error.
- The first redial is immediate. Later ones use the backoff in section 5.
- Connecting shows nothing for the first 2 seconds, so a short blip is invisible. Drafts, scroll position
  and the transcript stay on screen in every state.

## 7. Reconnect and resync

1. Connect, wait for `gateway.ready`, call `runtime.describe`.
2. `session.resume` the open chat first. Other chats attach when they are opened or have something to send.
3. `session.events.since` with the last `(replay_epoch, last_sequence)`. On `snapshot_required`, or a changed
   epoch, take one snapshot instead. Never both.
4. Drop any outbox entry the events or the snapshot show as admitted, then resend the rest.

Events at or below the last applied sequence are ignored, so a replay cannot draw a message twice.

## 8. Restart and backend switch

- While draining, the gateway either saves new input durably or refuses it with `runtime_draining`. It
  never accepts input it has not saved.
- Queued messages belong to the database, not the process, so the next gateway runs them.
- A turn cut off by a restart resumes from its transcript, and is told that the result of any command left in
  the background is unknown.
- After a hard kill it does not resume if an action with side effects has no recorded result, a person stopped
  it, it was already resumed twice, or its transcript can't be read. In a local chat it then closes with a
  `failed_turn` notice, and the messages behind it run, unless the person's Stop held them: those wait until
  the queue is resumed. An API turn waits for its caller.
- The notice's `display_metadata` is what a client needs to offer a retry: `admission_id` and `submission_id` of
  the lost message, the full `text` (every message that turn took, a blank line between them) and `attachments`
  as `[{path, mime}]`, which `prompt.submit` accepts for 24 hours. `attachments_lost: true` says some or all
  pictures are gone. A retry is a new message with a new `submission_id`.
- One retry may carry up to 20 of those retained pictures; a message may stage 10 new ones. A turn no person
  wrote, or whose joined messages were already answered, closes with a plain notice and no `display_metadata`.
- A turn killed before its message reached the transcript runs again from the saved message, with its
  attachments and its original `submission_id`.

## 9. Rules for wire changes

- New fields are optional, and new behaviour needs a capability. Never remove or repurpose a field an
  installed app reads.
- Compression or trimming must not drop `submission_id`, `admission_id`, `sequence`, `replay_epoch` or
  an error's reason.

## 10. What can still go wrong

- The device is lost, wiped, or has no space to save the message before its first attempt.
- The gateway's disk is full or its database is damaged. Messages wait on the client until it is fixed.
- The app is suspended by iOS before it sends. The message goes when the app next runs.
- The message is delivered, but the model provider fails the turn.
- After a hard kill, an API turn with an unfinished action holds the messages behind it until its caller
  resolves it.
- A hard kill between the model reading a steer and the transcript being saved can make it read that
  steer twice. The transcript shows it once.
- A client offline for more than 7 days with an unacknowledged message could send it twice.
- A client older than this contract still has the old steer behaviour.

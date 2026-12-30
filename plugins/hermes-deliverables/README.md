# Hermes Deliverables

A live Deliverables panel beside each Hermes Desktop chat. When a request has an outcome you can count or see, the
model calls `deliverable` to declare it with a starting value and again after each step. Desktop draws one widget
per `id`, grouped by `domain`:

| Call shape | Widget |
|---|---|
| `value` (+ `unit`, `baseline`, `target`, `better`) | A number that ticks between values, its change from the baseline, progress to the target and a sparkline |
| `stats: [{name, value, unit?, better?}]` | A row of named numbers (for example avg FPS, 1% low, hitches), each with its change and a sparkline |
| `image` (absolute path or http(s) URL) + `caption` | The latest screenshot, click to zoom, with a filmstrip of earlier frames |
| `status: "done"` | Marks the deliverable finished |

The tool stores nothing and makes no network calls; it checks the call and returns a short ack such as
`{"ok": true, "id": "tests", "kind": "metric"}`, or `{"ok": false, "error": "..."}` naming what to fix. The panel is
rebuilt from the calls in the transcript, so a resumed chat shows the same widgets. A local `image` path is checked
on the machine running the agent, and Desktop reads it through the same media loader as transcript images, so it also
works when the backend is remote.

The Desktop app gets no prompt text from this plugin. Surfaces that can't draw the panel (the CLI, Telegram and
other messaging platforms) get one line telling the model not to call the tool.

## Turning it on

The plugin ships with Hermes but is off by default, so a stock install's tools and prompt are unchanged:

```sh
pantheon plugins enable hermes-deliverables
```

or switch it on in Desktop under **Capabilities → Plugins**. Start a new chat to pick it up.

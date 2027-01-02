"""Synthetic GenUI gallery boards (`PARITY_GENUI_GALLERY_ONLY=1`): every block type, plus the reference board.

All content is synthetic. `fixture genui gallery <name>` draws the board named in GALLERY in its own reply.
`reference` keeps the structure of the board the redesign started from (a tip callout, a four-node flow whose
nodes each carry `holds` chips, a long phases table, a collapsed section and a ranked list, then actions) with
its private names replaced. `ugly` is the adversarial board: very long labels, a 12-column table, empty blocks,
a one-node flow and 30 chips. `/dashboard` answers with the `today` board so the Today page shows the same look.
"""

GALLERY_LONG = ("This note is deliberately long so it has to wrap across several lines in a narrow column, the way a "
        "real explanation does when the agent writes two or three sentences about one step instead of a label.")

GALLERY_REFERENCE = [
    {"type": "callout", "tone": "tip", "title": "The idea: a cheap map built from your own history, not a parser",
     "text": "Static code graphs struggle on mixed-language repos. Git history doesn't: every merged change already "
             "records which files change together, across Python, TypeScript and Rust. Combine that with a map of "
             "where every project lives, and a learning loop that writes down what each thread found. Nothing new "
             "goes into the prompt, and no new core tools, so the cache and answer quality stay as they are."},
    {"type": "flow", "id": "loop", "title": "How a new thread finds code", "direction": "right", "nodes": [
        {"id": "atlas", "label": "1. Atlas", "icon": "globe",
         "note": "Which machine and folder is this project on? Three nicknames for one project all resolve to one "
                 "entry with its build and run commands.", "holds": ["names", "machine:folder", "commands"]},
        {"id": "where", "label": "2. where <terms>", "icon": "search",
         "note": "Ranks files using past change titles and commit subjects, filenames and symbols, then pulls in "
                 "files that change together with them. Returns about 10 file paths with reasons, not contents.",
         "holds": ["change history", "co-change", "symbols"]},
        {"id": "read", "label": "3. Read + verify", "icon": "check",
         "note": "The agent still reads the actual source and runs tests. The index only decides where to look "
                 "first; it never stands in for reading the code.", "holds": ["source", "tests"]},
        {"id": "learn", "label": "4. Write back", "icon": "brain",
         "note": "When work lands, the merged change updates the index automatically. Anything non-obvious (a "
                 "gotcha, a new nickname) goes into the atlas or the skill.", "holds": ["merge", "aliases"]}]},
    {"type": "table", "caption": "Phases (about 4–5 days total, each one gated on the measurement)",
     "columns": [{"id": "p", "label": "Phase"}, {"id": "what", "label": "What"}, {"id": "where", "label": "Lives at"},
                 {"id": "eff", "label": "Effort"}],
     "rows": [{"cells": {"p": {"text": p}, "what": {"text": w}, "where": {"text": at}, "eff": {"text": e}}}
              for p, w, at, e in (
                  ("0. Baseline", "Replay 6 real past changes on the current setup. Record time to the first "
                   "correct file, tool calls, tokens, and whether the final diff matches what merged.",
                   "~/cache/eval/traversal/", "½ day"),
                  ("1. Atlas", "Scan the project folders on every machine over SSH. Produces one atlas file "
                   "listing names and nicknames, machine:folder, build and test commands.",
                   "new skill `codebase-atlas`", "½ day"),
                  ("2. where index", "Indexes change titles and bodies with their touched files, commit "
                   "subjects, a co-change graph and top-level symbols. Stored in SQLite with full-text search, "
                   "outside the repo. Updates incrementally from git.",
                   "codebase-atlas/scripts/where.py", "1½ days"),
                  ("3. Hook it in", "Add one line to the root guide: run `where` before exploring. Refresh the "
                   "index from a post-merge hook, plus a nightly job for the atlas.", "AGENTS.md, hooks", "½ day"),
                  ("6. Measure", "Rerun the Phase 0 replays. Keep the setup only if quality is equal or better "
                   "and time or tool calls drop by at least 30%.", "same eval folder", "½ day"))]},
    {"type": "section", "title": "Why this is safe for quality and the cache", "collapsed": True, "children": [
        {"type": "list", "items": [{"title": "Prompt cache", "subtitle": "No hooks that inject context every turn.",
                                    "icon": "lock"}]}]},
    {"type": "section", "title": "Your decisions", "children": [{"type": "list", "ranked": True, "items": [
        {"title": "Atlas scope", "subtitle": "Recommended: every machine over SSH, read-only, project folders only."},
        {"title": "Where it lives", "subtitle": "Recommended: a personal skill now, reusable across every repo."},
        {"title": "Auto-load?", "subtitle": "Recommended: no. The guide line plus the skill index is enough."}]}]},
    {"type": "actions", "items": [
        {"label": "Approve, start Phase 0", "run": "Approved with your recommended defaults. Start Phase 0."},
        {"label": "Skip baseline, build it", "run": "Approved, but skip the baseline and build phases 1–3 now."},
        {"label": "Change scope", "run": "I want to change the plan scope:"}]},
]

GALLERY_WORDS = [
    {"type": "heading", "text": "Weekend in the hills"},
    {"type": "text", "text": "The train leaves at 7:10 and takes about three hours. **Book early**: the Saturday "
                             "seats sell out by Wednesday. " + GALLERY_LONG},
    {"type": "callout", "tone": "tip", "text": "Sit on the left side for the valley views."},
    {"type": "callout", "tone": "warn", "title": "Heavy rain on Sunday",
     "text": "The pass road can close after 4 pm when it rains. Plan to be back down by lunch."},
    {"type": "callout", "tone": "danger", "text": "Your passport expires in 5 weeks."},
    {"type": "callout", "tone": "success", "text": "Hotel confirmed for both nights."},
    {"type": "row", "children": [{"type": "badge", "text": "Open now", "tone": "good"},
                                 {"type": "badge", "text": "Busy after 6", "tone": "warn"},
                                 {"type": "badge", "text": "Cash only"}]},
    {"type": "divider"},
    {"type": "source", "title": "Sources", "items": [
        {"label": "Rail timetable", "url": "https://example.com/rail", "kind": "web", "accessed": "2026-12-20",
         "note": "Winter schedule"},
        {"label": "Weather service", "kind": "web", "accessed": "2026-12-21", "note": "3-day outlook"}]},
    {"type": "row", "children": [{"type": "link", "text": "Book the train", "url": "https://example.com/book"},
                                 {"type": "button", "label": "Plan day 2", "run": "Plan day 2 of the trip"}]},
]

GALLERY_FLOWS = [
    {"type": "flow", "id": "tf", "title": "How a sentence becomes the next word", "nodes": [
        {"id": "tok", "label": "Tokens", "icon": "spark", "note": "The sentence is cut into pieces.",
         "holds": ["The", "cat", {"text": "sat", "tone": "accent"}]},
        {"id": "attn", "label": "Attention", "icon": "brain", "note": "Each piece looks at the others."},
        {"id": "out", "label": "Next word", "icon": "check", "note": "The likeliest piece comes out."}],
     "groups": [{"label": "Repeated", "nodes": ["attn"], "count": 6}]},
    {"type": "steps", "for": "tf", "title": "Walk through it", "items": [
        {"title": "Split", "text": "The sentence becomes **tokens**.", "node": "tok"},
        {"title": "Mix", "text": "Attention blends what each token means.", "node": "attn",
         "holds": {"attn": ["mixed"]}},
        {"title": "Pick", "text": "The model picks the likeliest next token.", "node": "out"}]},
    {"type": "flow", "id": "down", "title": "Release, top to bottom", "direction": "down", "nodes": [
        {"id": "build", "label": "Build", "note": "Compile on the build machine."},
        {"id": "test", "label": "Test", "note": "Run the journeys.", "holds": ["journeys", "unit"]},
        {"id": "ship", "label": "Ship", "note": "Publish to beta."}]},
    {"type": "layers", "title": "Network stack", "layers": [
        {"id": "app", "label": "Application", "tone": "green", "note": "What you see: mail, web, chat."},
        {"id": "tcp", "label": "Transport", "note": "Splits data into packets and checks they arrive."},
        {"id": "ip", "label": "Internet", "tone": "blue", "note": "Routes packets between networks."}]},
]

GALLERY_TABLES = [
    {"type": "table", "caption": "Phones compared",
     "columns": [{"id": "phone", "label": "Phone"}, {"id": "price", "label": "Price", "kind": "currency", "unit": "$"},
                 {"id": "battery", "label": "Battery (h)", "kind": "number"},
                 {"id": "camera", "label": "Camera", "kind": "bar", "max": 100}],
     "rows": [{"cells": {"phone": {"text": n}, "price": {"value": p}, "battery": {"value": b}, "camera": {"value": c}}}
              for n, p, b, c in (("Pixel 10a", 499, 27, 92), ("Nothing 4", 399, 31, 78),
                                 ("Galaxy A57", 449, 29, 84), ("iPhone 17e", 599, 24, 88))],
     "highlight": {"row": 0}},
    {"type": "table", "title": "Sortable, plain", "columns": ["City", "Rain (mm)", "Sun (h)"],
     "rows": [["Lisbon", 98, 5.1], ["Porto", 147, 4.2], ["Faro", 61, 6.4]]},
]

GALLERY_NUMBERS = [
    {"type": "kpis", "items": [
        {"label": "Revenue", "value": 72275, "unit": "$k", "previous": 70223, "spark": [61, 64, 63, 68, 70, 72]},
        {"label": "Churn", "value": 2.4, "unit": "%", "previous": 3.1, "invert_tone": True},
        {"label": "Active users", "value": 18420, "previous": 18420}]},
    {"type": "row", "children": [
        {"type": "progress", "title": "Budget used", "value": 3200, "goal": 5000, "unit": "$",
         "steps": [{"label": "Half", "at": 2500}],
         "segments": [{"value": 2000, "label": "Rent"}, {"value": 1200, "label": "Food"}]},
        {"type": "bar", "label": "Packed", "value": 6, "max": 9}]},
    {"type": "streak", "count": 4, "days": [{"label": "Mon", "done": True}, {"label": "Tue", "done": True},
                                            {"label": "Wed", "done": True}, {"label": "Thu", "done": True},
                                            {"label": "Fri", "today": True}]},
    {"type": "heatmap", "title": "Sleep score by week", "rows": ["Week 1", "Week 2", "Week 3"],
     "cols": ["Mon", "Tue", "Wed", "Thu", "Fri"],
     "values": [[72, 80, 64, 90, 77], [68, 74, 81, 70, 85], [88, None, 79, 83, 91]]},
]

GALLERY_LISTS = [
    {"type": "list", "title": "Cafés nearby", "ranked": True, "items": [
        {"title": "Third Wave", "subtitle": "80 Feet Road · quiet upstairs", "value": "4.5★", "bar": 4.5},
        {"title": "Dyu Art Café", "subtitle": "Garden seats", "value": "4.4★", "bar": 4.4},
        {"title": "Matteo", "subtitle": "Opens at 7", "value": "4.1★", "bar": 4.1}]},
    {"type": "timeline", "groups": [{"label": "Day 1 · Fri", "items": [
        {"time": "07:00", "title": "Shrine walk", "icon": "walk", "note": "Go early, before the crowds."},
        {"time": "12:30", "title": "Lunch by the river"}]}, {"label": "Day 2 · Sat", "items": [
            {"time": "08:30", "title": "Bamboo grove", "icon": "leaf"}]}]},
    {"type": "checklist", "title": "Packing", "items": [
        {"text": "Jacket", "done": True}, "Charger", {"text": "Passport", "group": "Papers", "state": "active"},
        {"text": "Rail pass", "note": "Collect at the counter", "state": "blocked"}]},
    {"type": "calendar", "date": "2026-12-21", "events": [
        {"title": "Standup", "start": "09:30", "end": "09:45", "place": "Video call"},
        {"title": "Design review", "start": "14:00", "place": "Room 2"}],
     "week": [{"date": "2026-12-21", "count": 2}, {"date": "2026-12-22", "count": 1},
              {"date": "2026-12-23", "count": 0}, {"date": "2026-12-24", "count": 3}]},
    {"type": "upnext", "items": [{"date": "2026-12-24", "title": "Sam's birthday", "kind": "birthday", "time": "08:00"},
                                 {"date": "2027-01-02", "title": "Dentist", "place": "High Street"}]},
]

GALLERY_LAYOUT = [
    {"type": "tabs", "tabs": [
        {"label": "Rent", "children": [{"type": "stat", "label": "Monthly", "value": 1450, "unit": "$"}]},
        {"label": "Buy", "children": [{"type": "stat", "label": "Mortgage", "value": 1720, "unit": "$"}]}]},
    {"type": "columns", "children": [
        {"type": "text", "text": "Renting keeps your savings free and moving is cheap."},
        {"type": "text", "text": "Buying costs more each month but builds equity after year six."}]},
    {"type": "tiles", "items": [
        {"title": "Old town", "subtitle": "Walk, 2 hours", "icon": "walk", "ask": "Add an old-town walk"},
        {"title": "Night market", "icon": "moon", "run": "Add the night market"},
        {"title": "Lake", "subtitle": "Boat at 4 pm", "icon": "leaf", "ask": "Add the lake"}]},
    {"type": "flip", "title": "Quick quiz", "cards": [{"front": "Most golds in 2023?", "back": "China · 201"},
                                                      {"front": "Next host city?", "back": "Nagoya"}]},
    {"type": "section", "title": "Getting there", "children": [
        {"type": "text", "text": "Fly to the coast, then three hours by road."}]},
]

GALLERY_TOOLS = [
    {"type": "form", "id": "trip", "title": "Plan the weekend", "fields": [
        {"id": "where", "kind": "radio", "label": "Where", "value": "Hills", "options": ["Hills", "Beach", "City"]},
        {"id": "spend", "kind": "slider", "label": "Budget", "max": 30, "value": 12, "unit": "k"},
        {"id": "notes", "kind": "text", "label": "Anything else?", "placeholder": "Dogs, diets, early starts"}]},
    {"type": "calculator", "title": "Loan", "inputs": [
        {"id": "p", "label": "Loan", "max": 800000, "value": 400000, "unit": "$"},
        {"id": "r", "label": "Rate %", "min": 2, "max": 9, "value": 5.5},
        {"id": "n", "label": "Years", "min": 5, "max": 30, "value": 25}],
     "outputs": [{"label": "Monthly payment", "formula": "emi(p, r, n)", "unit": "$"}]},
    {"type": "chart", "kind": "bar", "title": "Revenue by quarter", "unit": "$M", "x": ["Q1", "Q2", "Q3", "Q4"],
     "series": [{"name": "Revenue", "data": [4.2, 5.1, 6.3, 5.8]}]},
]

GALLERY_UGLY = [
    {"type": "callout", "tone": "info", "title": "A title that keeps going " * 4, "text": GALLERY_LONG + " " + GALLERY_LONG},
    {"type": "flow", "id": "one", "title": "One lonely step", "nodes": [{"id": "only", "label": "Only step"}]},
    {"type": "flow", "id": "chips", "title": "Thirty chips", "nodes": [
        {"id": "a", "label": "A box with a very long label that should wrap instead of overflowing",
         "note": GALLERY_LONG, "holds": [f"chip {i}" for i in range(30)]},
        {"id": "b", "label": "B", "holds": ["short"]}]},
    {"type": "table", "caption": "Twelve columns",
     "columns": [{"id": f"c{i}", "label": f"Column {i + 1}"} for i in range(12)],
     "rows": [{"cells": {f"c{i}": {"text": f"r{r} value {i}" if i else f"Row {r} with a long name"}
                         for i in range(12)}} for r in range(3)]},
    {"type": "table", "caption": "No rows", "columns": ["Name", "Value"], "rows": []},
    {"type": "list", "title": "Empty list", "items": []},
    {"type": "kpis", "items": []},
    {"type": "checklist", "title": "Empty checklist", "items": []},
    {"type": "row", "children": [{"type": "badge", "text": f"tag {i}"} for i in range(30)]},
]

GALLERY_TODAY = [
    {"type": "briefing", "greeting": "Good morning", "temp": 7, "counts": {"need": 2, "handled": 3, "overdue": 0}},
    {"type": "weather", "temp": 7, "place": "Lisbon", "condition": "Cloudy", "high": 12, "low": 5},
    {"type": "checklist", "title": "Today", "items": [{"id": "t1", "text": "Send the invoice"},
                                                      {"id": "t2", "text": "Call the plumber", "done": True}]},
    {"type": "upnext", "items": [{"date": "2026-12-24", "title": "Sam's birthday", "kind": "birthday"}]},
]

# Drawings as the gateway serves them: read from the model's svg by core/drawing.py (`compile_svg`).
# This file is pasted into one script with no folder of its own, so it can't call that itself.
_PHONE = {"w": 400.0, "h": 190.0, "items": [
    {"k": "path", "d": [["M", 130.0, 95.0], ["L", 156.0, 95.0]], "stroke": "blue", "sw": 1.5, "dash": [5, 5], "anim": "flow"},
    {"k": "path", "d": [["M", 156.0, 95.0], ["L", 148.5, 99.12], ["L", 148.5, 90.88], ["Z"]], "fill": "blue"},
    {"k": "path", "d": [["M", 260.0, 80.0], ["C", 280.0, 80.0, 270.0, 40.0, 288.0, 40.0]], "stroke": "muted", "sw": 1.5},
    {"k": "path", "d": [["M", 288.0, 40.0], ["L", 280.5, 44.12], ["L", 280.5, 35.88], ["Z"]], "fill": "muted"},
    {"k": "path", "d": [["M", 260.0, 110.0], ["C", 280.0, 110.0, 270.0, 150.0, 288.0, 150.0]], "stroke": "muted", "sw": 1.5},
    {"k": "path", "d": [["M", 288.0, 150.0], ["L", 280.5, 154.12], ["L", 280.5, 145.88], ["Z"]], "fill": "muted"},
    {"k": "rect", "x": 10.0, "y": 70.0, "w": 120.0, "h": 50.0, "r": 10.0, "fill": "panel", "stroke": "line", "sw": 1.0},
    {"k": "text", "x": 70.0, "y": 100.0, "t": "Your phone", "size": 14.0, "anchor": "middle", "fill": "ink", "bold": True},
    {"k": "rect", "x": 160.0, "y": 60.0, "w": 100.0, "h": 70.0, "r": 10.0, "fill": "blue", "fa": 0.14, "stroke": "blue", "sw": 1.0},
    {"k": "text", "x": 210.0, "y": 92.0, "t": "Gateway", "size": 14.0, "anchor": "middle", "fill": "ink", "bold": True},
    {"k": "text", "x": 210.0, "y": 112.0, "t": "decides", "size": 12.0, "anchor": "middle", "fill": "muted"},
    {"k": "rect", "x": 290.0, "y": 15.0, "w": 100.0, "h": 50.0, "r": 10.0, "fill": "panel", "stroke": "line", "sw": 1.0},
    {"k": "text", "x": 340.0, "y": 45.0, "t": "Model", "size": 14.0, "anchor": "middle", "fill": "ink"},
    {"k": "rect", "x": 290.0, "y": 125.0, "w": 100.0, "h": 50.0, "r": 10.0, "fill": "panel", "stroke": "line", "sw": 1.0},
    {"k": "text", "x": 340.0, "y": 155.0, "t": "Your files", "size": 14.0, "anchor": "middle", "fill": "ink"}]}
_COLOURS = {"w": 400.0, "h": 150.0, "items": [
    {"k": "rect", "x": 10.0, "y": 10.0, "w": 88.0, "h": 36.0, "r": 8.0, "fill": "blue", "fa": 0.14, "stroke": "blue", "sw": 1.0},
    {"k": "text", "x": 54.0, "y": 33.0, "t": "blue", "size": 14.0, "anchor": "middle", "fill": "ink"},
    {"k": "rect", "x": 107.0, "y": 10.0, "w": 88.0, "h": 36.0, "r": 8.0, "fill": "teal", "fa": 0.14, "stroke": "teal", "sw": 1.0},
    {"k": "text", "x": 151.0, "y": 33.0, "t": "teal", "size": 14.0, "anchor": "middle", "fill": "ink"},
    {"k": "rect", "x": 204.0, "y": 10.0, "w": 88.0, "h": 36.0, "r": 8.0, "fill": "green", "fa": 0.14, "stroke": "green", "sw": 1.0},
    {"k": "text", "x": 248.0, "y": 33.0, "t": "green", "size": 14.0, "anchor": "middle", "fill": "ink"},
    {"k": "rect", "x": 301.0, "y": 10.0, "w": 88.0, "h": 36.0, "r": 8.0, "fill": "amber", "fa": 0.14, "stroke": "amber", "sw": 1.0},
    {"k": "text", "x": 345.0, "y": 33.0, "t": "amber", "size": 14.0, "anchor": "middle", "fill": "ink"},
    {"k": "rect", "x": 10.0, "y": 58.0, "w": 88.0, "h": 36.0, "r": 8.0, "fill": "red", "fa": 0.14, "stroke": "red", "sw": 1.0},
    {"k": "text", "x": 54.0, "y": 81.0, "t": "red", "size": 14.0, "anchor": "middle", "fill": "ink"},
    {"k": "rect", "x": 107.0, "y": 58.0, "w": 88.0, "h": 36.0, "r": 8.0, "fill": "pink", "fa": 0.14, "stroke": "pink", "sw": 1.0},
    {"k": "text", "x": 151.0, "y": 81.0, "t": "pink", "size": 14.0, "anchor": "middle", "fill": "ink"},
    {"k": "rect", "x": 204.0, "y": 58.0, "w": 88.0, "h": 36.0, "r": 8.0, "fill": "purple", "fa": 0.14, "stroke": "purple", "sw": 1.0},
    {"k": "text", "x": 248.0, "y": 81.0, "t": "purple", "size": 14.0, "anchor": "middle", "fill": "ink"},
    {"k": "rect", "x": 301.0, "y": 58.0, "w": 88.0, "h": 36.0, "r": 8.0, "fill": "panel", "stroke": "line", "sw": 1.0},
    {"k": "text", "x": 345.0, "y": 81.0, "t": "gray", "size": 14.0, "anchor": "middle", "fill": "ink"},
    {"k": "rect", "x": 14.0, "y": 120.0, "w": 16.0, "h": 16.0, "r": 8.0, "fill": "blue", "anim": "pulse"},
    {"k": "text", "x": 38.0, "y": 132.0, "t": "A pulsing dot", "size": 12.0, "anchor": "start", "fill": "muted"},
    {"k": "path", "d": [["M", 190.0, 128.0], ["L", 380.0, 128.0]], "stroke": "muted", "sw": 1.5, "dash": [5, 5]}]}

GALLERY_VISUALS = [
    {"type": "drawing", "title": "Where a message goes", "scene": _PHONE,
     "alt": "Your phone sends to the gateway, which splits the work between the model and your files."},
    {"type": "mockup", "title": "A call, on the phone", "alt": "A chat with a call bar under it.", "body": [
        {"box": [
            {"box": [{"text": "Can you check the oven timer?"}], "look": "mine"},
            {"box": [{"text": "Eleven minutes left. I'll tell you when it's done, so you can leave the kitchen."}],
             "look": "bubble"},
            {"box": [{"dot": "blue", "pulse": True}, {"text": "Listening"}, {"space": True},
                     {"text": "2:14", "tone": "muted", "size": "small"}, {"button": "End", "tone": "red"}],
             "dir": "row", "look": "pill"}], "look": "panel", "gap": 12},
        {"box": [
            {"box": [{"ring": "Noah", "tone": "blue", "pulse": True}, {"text": "Listening", "size": "small"}],
             "look": "outline", "grow": True, "align": "center"},
            {"box": [{"text": "Battery", "size": "small"}, {"text": "72%", "size": "number"},
                     {"bar": 0.72, "tone": "green"}, {"line": True},
                     {"box": [{"icon": "clock"}, {"text": "About five hours left"}], "dir": "row"}],
             "look": "outline", "grow": True}], "dir": "row"}]},
    {"type": "draft", "title": "Email to Sam", "send": "Send it",
     "text": "Hi Sam,\n\nThe kitchen quote came in at $4,200, which is under what we planned. I'd like to say yes on "
             "Friday unless you see a problem.\n\nThanks,\nAlex"},
]
GALLERY_NEXT = [{"label": "Show it on a tablet", "run": "Draw the call screen for a tablet."},
                {"label": "What does it cost?", "run": "What would the call feature cost to run?"}]
GALLERY_PALETTE = [
    {"type": "drawing", "title": "Every colour", "scene": _COLOURS, "alt": "One box in each colour."},
    {"type": "drawing", "title": "A drawing this app can't read", "scene": None,
     "alt": "Two boxes joined by an arrow: the phone on the left, the gateway on the right."},
]

# name: (address, words in the reply, blocks)
GALLERY = {
    "reference": ("9e1f2a30", "Here is the plan.", GALLERY_REFERENCE),
    "words": ("9e1f2a31", "Text, callouts and links.", GALLERY_WORDS),
    "flows": ("9e1f2a32", "Flows, steps and layers.", GALLERY_FLOWS),
    "tables": ("9e1f2a33", "Tables.", GALLERY_TABLES),
    "numbers": ("9e1f2a34", "Numbers.", GALLERY_NUMBERS),
    "lists": ("9e1f2a35", "Lists and dates.", GALLERY_LISTS),
    "layout": ("9e1f2a36", "Tabs, columns and tiles.", GALLERY_LAYOUT),
    "tools": ("9e1f2a37", "A form, a calculator and a chart.", GALLERY_TOOLS),
    "visuals": ("9e1f2a39", "A drawing, a mockup and a draft.", GALLERY_VISUALS),
    "palette": ("9e1f2a3a", "Every colour a drawing can use.", GALLERY_PALETTE),
    "ugly": ("9e1f2a38", "The awkward cases.", GALLERY_UGLY),
}


def gallery_board(text):
    """(address, reply, board) for a `fixture genui gallery <name>` prompt, else None."""
    name = text.removeprefix("fixture genui gallery ").strip()
    if not text.startswith("fixture genui gallery ") or name not in GALLERY:
        return None
    address, words, blocks = GALLERY[name]
    return address, f'{words}\n\n::blocks{{id="{address}"}}', {
        "version": 2, "blocks": blocks, **({"follow_ups": GALLERY_NEXT} if name == "visuals" else {})}

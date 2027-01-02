# Changelog

All notable changes to this plugin. Versions follow [Semantic Versioning](https://semver.org).

## Unreleased

- **drawing**: a free-form picture. The model writes a small SVG; the gateway reads it into plain shapes in the
  reader's own colours and the apps paint those. Words that run past an edge or over each other come back to the model
  to fix.
- **mockup**: a screen or card sketched from nested boxes that size themselves.
- **draft**: words to edit in place, copy or send back.
- A tag written inside a sentence becomes its own paragraph instead of showing as code.

## 0.4.0 — boards you keep working on

The biggest release so far, and most of it was built by contributors. Thank you, all of you (see the end).

### A board you can keep working on

- **Ask for a change and the board updates in place** (#55): "add Medicines to that checklist", "put the chart on
  top". The same board keeps drawing, now in its latest version, and earlier versions stay one click away. Boards
  can link to each other, too.
- **Your own answers stay.** Ticks, sent forms, sliders, tabs and drafts belong to the board, so they survive
  changes to the rest of the board and every reopen. Editing a checklist's own items still starts its ticks afresh.
  A board reopened after a save picks up the ticks saved since (#91).
- **Place a block left, center or right** (#54), one block at a time or the whole board at once. A board that asks
  for nothing draws exactly as before.
- **Kept sidebar pages that refresh themselves show a Live badge** (#71).

### Read it bigger, take it with you

- **Full screen** (#72): an expand control on every board opens it across the whole window. Escape or the close
  button brings you back. Every block keeps its own height there, so a long table or a tall chart scrolls instead of
  being squeezed (#92).
- **Export** (#75): save a chart as a PNG, a table as a CSV, or the whole board as Markdown or JSON. You always get
  the version on screen. The export buttons step aside in full screen.

### Keep the conversation going

- **Follow-up suggestions** (#74): a board can carry one to four tappable prompts under it. One tap sends it, and the
  board tells you where it went: sent, waiting in the message box, or blocked.
- **Tick table rows, then send them** (#77): `interactive: true` on a structured table adds a tick to each row and
  one button. The ticked rows go to the chat as one message, with the column names, so the model knows what each
  value means. Ticks follow the rows through search and paging.
- **Buttons can't run commands.** A button's message that starts with `/`, `!` or `@`, or carries an `@file:`-style
  reference, is refused, because Hermes would act on it before the model saw it. That now holds even when an
  invisible character is hidden in front of the command (#95).

### A lighter guide for the model

- **The model reads a short menu instead of every block's fields** (#49). The `show_blocks` description is now one
  line per block on what it's for, and a new tool, `block_guide`, returns the fields and an example only for the
  blocks the model is about to draw. A new field costs nothing until its block is used.
- **Measured on the eval prompts** (boards that reached the reply, out of 34): Gemma 4 31B 17 → 28, Qwen3.6 35B 32 →
  30–31 (within run-to-run noise), DeepSeek V4.1 Flash 34 → 34. Prompt tokens per request dropped from about 11,500
  to 6,000.
- **Three judgment lines head the menu** (#58): lead with the answer, a plain board is a fine answer, and never
  decorate just to decorate.
- **A refused board says how to fix it** (#48), with the refused blocks' fields and example, so the model can fix
  them in the same turn.
- **Smaller models finish more often.** A drawn board's answer says not to draw it again, `block_guide` ends with the
  next step, and a reply that lost its board's tag gets it back.
- **An eval set and runner** (#43, #46) score how well a model uses the blocks; see `evals/README.md`.
- `HERMES_GENUI_GUIDE=full` brings back the old full guide, as a fallback for this release.

### New in the blocks

- **chart:** a caveat line, axis names, stepped lines, sorted bars and a height (#29); scatter and waterfall (#34);
  histogram and range (#35).
- **table:** typed columns (number, currency, percent, date, badge, link, bar, sources), a search box, ten-row pages
  and totals (#41).
- **kpis:** give the previous value and the change is worked out for you (#31).
- **list:** a scaled bar beside a numeric row (#30).
- **progress:** rings, gauges, threshold bands and segments (#33).
- **checklist:** item states (active, blocked, skipped), an owner and a note (#32); a compact phase strip and source
  ids (#40).
- **source:** a numbered list of sources, each with its kind, date and note (#38).
- **images:** pictures from Hermes's own image tools can be drawn, and four or more photos open as a gallery grid
  (#20).
- **`null` means unknown, never zero** (#36): a missing value shows as missing ("no data", or a dash in a table) instead of a made-up 0.

### Recipes

- Explanations and comparisons are routed better, and a comparison shows its key tradeoffs up front (#56).
- Comparing architectures draws the flows side by side with the blocks that already exist (#90).
- The stock dashboard leads with its verdict (#57).

### Fixes

- **Boards no longer arrive empty on local llama.cpp models** (#93). The item lists in `show_blocks` now say they
  are open objects, so a grammar-constrained server stops sending `[{}]` (#86).
- **A board shows even when its tag isn't on a line of its own.** Two boards' tags one under the other, or a tag
  right under a sentence, shared a paragraph and showed as text. Each tag now gets a paragraph of its own.
- **Photo and price boards get a forgotten tag back too.** Boards drawn by `find_photos` and `market_history`
  join the safety net that puts back a tag the reply left out.
- **Gemma and other small models draw instead of writing a made-up tag** (#44). On the eval prompts, Gemma 4 12B went
  from 11 to 20 of 34, and from 20 made-up tags to none.
- **One broken block no longer blanks the whole board** (#45). It becomes a one-line note and the rest still draws.
- A stray or unloadable board tag draws nothing, instead of a note that never goes away (#16).
- The mouse wheel scrolls past a short table instead of getting stuck on it (#19).
- The checklist bar and the steps dot move smoothly, with one easing for everything that moves (#60, #61).
- Text files check out with LF line endings on every OS (#69), and the test suite passes on Windows (#84).
- The README says the Webapp works on phones now, and points dashboard and phone-app users to it (#85).

### Known issues

- **A model sometimes writes a made-up board tag instead of drawing.** Seen with GLM-5.3 Flash: after a refusal, or
  without trying at all, it wrote a tag of its own (`::blocks{"id":"pack-goa-wkd"}`) and called no tool, so the
  board it mentions doesn't appear. Its written answer still arrives. A safety net for this is planned for 0.5.

### Thanks

- **@apoapostolov** for the chart, table, kpis, list, progress, checklist and source fields, the image tools, the
  interactive table, the motion fixes, the eval prompts, and for helping shape the new guide.
- **@leosgarza** for Living Boards, placement, the Live badge, full screen, follow-up suggestions, export, the stray
  tag fix, and the judgment lines.
- **@phild4747** for the explain and compare recipes, architecture comparisons, and the saved-ticks fix.

And thank you to everyone who reported an issue, among them @GeorgeChaparov (#86).

## 0.3.1 — asks before touching your scheduled jobs

From the Hermes plugin-catalog review of 0.3.0.

- **A deleted assistant job stays deleted** unless you say otherwise. When the 30-minute mail check or the ideas job
  is gone, the model now asks whether to turn it back on, instead of re-creating it. On yes it brings back every
  missing job (the ideas job too, when ideas are on); on no it stops the assistant, or just turns ideas off. A
  local-only profile isn't offered its real-mail check back.
- **A refresh schedule you changed is kept** until you answer: the model asks whether to keep it or make the dashboard
  Refresh-only, instead of resetting it.
- **"No scheduled jobs that send data to the model" is now a plugin setting**, `local_only` (Hermes Desktop's
  plugin settings, or `plugins.entries.hermes-genui.settings.local_only` in `config.yaml`), since `.env` is for
  secrets. The plugin no longer reads `HERMES_GENUI_LOCAL_ONLY` from `.env`: if you set it there, set the plugin
  setting instead. A setting that can't be read counts as on.
- **The setting now also stops jobs made before it was switched on.** A real-mail check reads nothing and ends, and
  a kept page keeps its last snapshot instead of refreshing. Before, it only refused new setups.

## 0.3.0 — Today, and dashboards you keep

### Today, kept by a personal assistant

- **A personal assistant you set up in one sentence** (*Set up my personal assistant*, *Build my Today page*). A
  scheduled Hermes job checks your mail and calendar every 30 minutes, through an MCP server with mail and calendar
  tools, or on a sample mailbox to try it out.
- **It keeps track.** Each check first reads what is already open, then opens, moves or closes items: bills,
  renewals, orders, events, replies owed, alerts. A close needs a reason and the mail that proves it (*Paid ·
  confirmation mail*), and changes nothing else about the item. Overdue, due today and due soon are worked out from
  the dates by the plugin, so a bill turns red at midnight without a check.
- **The Today page:** a band with the greeting, the weather and one sentence about the day; Up next cards with their
  state; a **Needs you / Handled** switch with a help button and Details on every item, and Reopen on what the
  assistant closed; and **Prepared for you**, photo ideas for a birthday, a guest or a trip.
- **Prepared ideas and pay links** come from a second job that searches the web and cannot read mail. A pay or
  renew link is kept only when it is on the site the bill came from. Optional, asked at setup.
- **A look-alike sender** asking for money or a login is flagged, gets no link and no ideas.
- **The sample mailbox** tells a two-act story (*Bring in the next sample mail*, *Reset the sample mailbox*), and
  costs no model calls while nothing new arrives.
- **Design my Today page:** one form for your name, city, prepared ideas, today's calendar, extra tabs and up to three
  sections from your MCP servers.
- The assistant never sends, pays, replies or deletes. Buttons on Today only fill the message box.

### Dashboards from your own data

- **Drawn in chat, kept in the sidebar.** Ask for a dashboard; it is drawn from your MCP servers and tools with a
  verdict, insights, tabs, charts and tables. **Keep in sidebar** (or *pin it to my sidebar*) makes that design a
  page.
- **Refresh** repeats exactly the tool calls that built the page and redraws the same layout, so unchanged data
  gives unchanged numbers. Only read-only calls are recorded. A page can refresh on a schedule you ask for.
- Briefs for executive, security and sales dashboards in `templates/`.

### Blocks and tools

- **New blocks:** `weather`, `upnext` and `calendar` (a day at a glance). Three more are drawn only on the Today
  page and are not offered to the model: `briefing`, `tracker`, `prepared`.
- `upnext` cards can carry a state (*Overdue · 1 day*) and a compact layout.
- Tiles may be plain facts with no action (#7). A tile's subtitle reads in up to three lines, cut between words,
  on a card that keeps its shape (#12).
- Checklist items may carry an `id`, so a tick follows the item.
- **New tools:** `dashboard` (Today's layout), `board_page` (kept pages), `assistant_setup`, `assistant_items`, and
  the jobs' own `assistant_open`, `assistant_inbox`, `assistant_calendar`, `assistant_report`, `assistant_ideas`.
- **New recipes:** `personal-assistant`, `today-designer`, `today-page`, `assistant-check`, `assistant-ideas`,
  `page-refresh`.
- The block description budget rises to 3,500 tokens.

### Where it works, and privacy

- **The Hermes Webapp** draws boards, Today and kept pages. The plugin has to be switched on in each browser and at
  each address; the README says how.
- **Not on iPhone or iPad yet:** the Hermes Webapp itself fails to render in every browser there
  (hermes-agent#148538), so nothing can be drawn. Safari on a Mac needs the README's one-line workaround.
- **`HERMES_GENUI_LOCAL_ONLY=1`** in a profile's `.env` turns off the real-mail assistant, prepared ideas and kept
  dashboards there, for profiles whose data must not go to a model on a schedule.
- The README lists what each new feature sends and stores.

### Fixes

- Boards drawn in one profile now load when their session is opened from another profile, and new board ids are
  unique across every profile on the machine (#6, #8).
- `market_history` builds its date labels without the glibc-only `%-d`, so 5-day to 3-month charts work on Windows
  (#1, #2).
- Docs: which surfaces draw boards, and the one that shows the raw tag (#3, #5, #9).

### Thanks

@apoapostolov (#1, #2), @Huy3ko (#3), @phild4747 (#7), @nubsors (#6), @zunami (#9) and @leosgarza (#10, #12).

## 0.2.0 — first public release

- **About 30 blocks:**
  - **charts:** line with gain/loss colouring, columns that turn sideways for rankings, donut, stacked, area, combo,
    heatmap;
  - **numbers and lists:** KPI cards with trend lines, sortable tables with mini bars;
  - **plans and media:** timelines, checklists that save ticks, photos, tiles, flash cards;
  - **interactive:** calculators with live charts, forms, buttons;
  - **explainers:** flow diagrams whose boxes hold what's in them and send packets as you step, step-by-step
    walkthroughs, simulations you play over time, and stacks drawn in light 3D;
  - **layouts:** columns, grid, tabs, sections, rows.
- **One shared hover card** on every chart, with keyboard support.
- **Short big numbers in the reader's own language:** 4.21B, 4,21 Mrd., ₹18.4L.
- **Recipes** for trips, comparisons, what-ifs, stock dashboards, dashboards, reports, learning, explainers and
  trackers. They install with the plugin and are read-only; a recipe builder saves your own.
- **`market_history`:** prices from Yahoo Finance, as a one-stock board or a comparison of up to 3.
- **`find_photos`:** photos from Wikimedia Commons, Openverse and page images from your web search, plus Unsplash,
  Pexels and Tavily with keys.
  - Fetches are https only and public addresses only, with redirects checked.
  - Recent searches are remembered.
  - A source that fails is rested for 10 minutes.
- **A text fallback** for Telegram, the CLI and other chat apps.

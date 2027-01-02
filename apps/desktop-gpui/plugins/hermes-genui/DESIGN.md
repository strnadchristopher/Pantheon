# GenUI blocks: design system

How every block the agent draws should look in the native client. The plugin (`src/*.rs`) decides
structure (which block is a card, what is a tile, a chip, a step); the host paints it through the
helpers in `apps/desktop-gpui/src/plugin_design.rs`. A size, gap or colour written inline in a block is a bug:
add it here and to the helpers, or use one that exists.

## Principles

- **Cards group, whitespace separates.** A block that holds things (a flow, a table, a list, a form, a
  chart, a callout) sits on one card with its title inside. Items inside a card are tiles: fill only, no
  border. Never a box inside a box inside a box: a card inside a card draws as a tile, and the chat
  adds no sheet around a board.
- **Colour is rare.** Neutral greys do the work. The accent marks one thing: the active step, a link, a
  chip the author marked `"tone": "accent"`. The main action is filled in ink, not in colour. Data
  marks (a progress or meter fill, a single-series chart) are softened ink; categorical colour starts
  at a chart's second series, and a full meter turns the success tone. Tones (tip, warn, danger, success) are a small icon or a tinted word, never a flooded box.
- **Calm, readable text.** Titles are stronger than notes by weight and colour; reading text has roomy
  leading; secondary facts are smaller and muted. Inline `**bold**` and `` `code` `` render as marks,
  never as asterisks or backticks.
- **One marker per step.** A flow step is a number in a small circle. No bars, rails, arrows or icons
  competing with it; a label that already starts with "1." gives its number to the marker.

## Tokens

| Token | Value | Use |
|---|---|---|
| Spacing | 4, 8, 12, 16, 24 | 4 tight inner gaps; 8 inside tiles; 12 between a card's parts and between tiles; 16 card padding and between blocks |
| Card radius | 12 | block cards |
| Inner radius | 8 | tiles, buttons, inputs, tab bars |
| Chip radius | 6 | chips, tabs, header sort controls |

Type scale (five sizes; emphasis is weight and colour, never a new size):

| Step | Size / leading | Weight | Colour | Use |
|---|---|---|---|---|
| Display | 20 / 28 | semibold | ink | a board's own title, a lead reading |
| Title | 16 / 24 | semibold | ink | a card's title, a section heading |
| Label | 14 / 20 | medium | ink | buttons, tabs, field names |
| Strong | 14 / 20 | semibold | ink | an item's name: a tile, a list row |
| Body | 14 / 22 | regular | ink at 84% | reading text, table cells |
| Caption | 12 / 16 | regular | muted | notes under a label, units, table headers, chips |
| Number | 28 / 34 | semibold | ink | the one big number of a stat, meter, streak or weather card |

Surfaces (all from theme tokens):

| Surface | Dark | Light | Glass |
|---|---|---|---|
| Card | ink 4% + edge ink 8% | elevated + edge ink 9% | elevated at 86–92% + edge ink 12% |
| Tile | ink 5% | ink 3.5% | ink 5% |
| Chip | ink 8% | ink 6% | ink 8% |

A board inside a reply is at most 820 wide, unless it holds a table of more than six columns. Its
`follow_ups` are a row of secondary buttons under it.

## Interaction

Everything clickable is built on the shell `button`: a keyboard focus ring (only while navigating by
keyboard), a hover fill and a press fill. Hover and press change colour only, so nothing moves.

| Control | Rest | Hover | Press |
|---|---|---|---|
| Primary (first action, form submit) | ink fill, page-colour text | ink 88% | ink 78% |
| Secondary button | chip fill | ink 10% | ink 11% |
| Ghost (links, Refresh board) | none | ink 6% | ink 11% |
| Tab (tabs, steps, radio fields) | muted text on the bar | ink 6% | ink 11% |
| Clickable tile (tiles, flip cards) | tile fill | ink 8% (dark) / 6% | ink 11% |
| Disclosure heading (section) | none, chevron muted | ink 6% | ink 11% |

There is no disabled state in the block vocabulary: a sent form shows its answers and "Sent" instead
of a dead button. Charts keep their own press, hover and keyboard behaviour (`plugin_chart.rs`).

## Blocks

- **callout**: a card (a tile inside another card) with a 16 px tone icon; its title in Strong inside.
- **flow**: one card; each node a tile with its step marker, its name in Strong, its note in Body and
  its `holds` as neutral chips. `right` flows wrap two by two in a narrow chat (four nodes) and sit in
  one row when wide; `down` flows stack tiles 8 px apart. The active node (from `steps`) fills its
  marker with the accent. Groups read as a caption sentence.
- **steps / layers**: a card with a segmented bar of the step names and the step's text under it.
- **table**: a card; a quiet Caption header; 44 px rows split by hairlines; numbers right aligned; each
  column starts at its longest word and grows by its typical length, so long cells wrap; a table wider
  than its card scrolls sideways inside it (a vertical wheel still scrolls the page).
- **kpis / stat / progress / bar / streak / weather**: their own card, the reading in Number; number
  cards side by side share one height.
- **list / timeline / calendar / upnext / checklist / source**: a card of rows, no dividers; a rank is
  a muted number, a time sits on a quiet rail, a date is a small tile. Empty: "Nothing here yet."
- **tabs**: a segmented bar that hugs its labels; the tab's blocks below.
- **tiles / flip**: clickable tiles in a wrapping row.
- **actions**: the first is Primary, the rest secondary. **button / link**: secondary, link in accent.
- **form / calculator / simulate / app**: a card; radio choices as a segmented bar; the first result
  of a calculator is the big reading.
- **drawing**: no card, its title above it. The gateway reads the model's SVG into plain shapes
  (`plugins/hermes-genui/core/drawing.py`) and only those reach the app (`plugin_scene.rs`). Colours are
  names (`scene::tone`), so a drawing follows the theme. It grows to 1.15 times its own size, shrinks to
  0.72, then scrolls sideways. Motion plays for 8 seconds when it appears, then rests.
- **mockup**: no card, its title above it, at most 560 wide (`plugin_mock.rs`). Its boxes size and wrap
  themselves; nothing in it can be pressed.
- **draft**: a card with the words in an editor, one Primary that sends them back whole, and Copy.
- A drawing or mockup the app can't read draws its `alt` words on a card, never its source.
- **heading / text / divider / badge / images**: loose, between cards.

The block JSON contract does not change for any of this: an old board draws in the new look as it is.

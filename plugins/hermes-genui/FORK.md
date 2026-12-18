# Hermes GenUI 0.4.0

Sagar Mainkar created Hermes GenUI. The fork vendors the runtime, read-only recipes and built Desktop module from revision `4d20b252a47b61df1e43465ce8b0bba4ce5410af`. The upstream README and MIT license are included verbatim. [Upstream source and renderer build inputs](https://github.com/sagarmainkar/hermes-genui/tree/4d20b252a47b61df1e43465ce8b0bba4ce5410af) · [Contributor credits](README.md#-credits) · [License](LICENSE)

The fork backend at `e1db5c312d2541c8634f3b4d231553a6a787517c` reports 0.20.3 from its tag history. The bundled manifest accepts that version. The upstream catalog package requires Hermes 0.22.5 or later. The fork's board store reads and updates boards within the profile bound to the request. The fork adapts the generated Desktop module and loads it through the bundled Desktop entry, which supplies the transcript owner and an owner-bound REST transport. Board state, mounts, navigation and delayed edits follow that owner. The backend also partitions its drawn-board fallback, surface hints and photo-search caches by profile home.

The fork adds to the upstream plugin (the README and changelog stay upstream's):

- **The `app` block**: a small live tool the model writes as data. It holds up to 8 named numbers, with controls bound to them (number, stepper, slider, choice, toggle). Results are worked out from formulas. Buttons `set` numbers with formulas or `send` a message. Notes show while a formula holds, and text takes `{formula}` holes. Formulas use the calculator's bounded grammar, which now includes `floor`, `ceil`, `clamp` and `mod`. Pantheon Desktop draws the block natively and saves the reader's numbers with the board. Text surfaces get the starting values worked out (`blocks/app.py`, `blocks/formula.py`).
- **One-call drawing**: the menu guide sends the model straight to `show_blocks`. It asks `block_guide` only for a block it hasn't used in the conversation. A refusal carries each refused type's fields and example once, at most 4,000 characters in all.

| Generated Desktop module | SHA-256 |
| --- | --- |
| Upstream at the revision above | `c284fb800dd6dcd88e61bb2996d6e6d70f88efd485d62f065faf7154d3d1b60c` |
| Fork adaptation required in release archives | `7a9ae99006a9218fd93e124ea87761d6fe85008b2c6c030e624fd8601bd63aac` |

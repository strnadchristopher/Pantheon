# gpui 0.2.2, with one fix

The crates.io release, without its examples. Only `src/elements/text.rs` differs (`TextLayout::layout`):

- A truncated text keeps its own font runs at every measurement. Before, a narrow first measurement
  shortened them for good, and the end of the text was drawn in the system's default font.
- A text that does not wrap is laid out again when the width it may fill changes, so it ends in `…`
  instead of being cut.

Drop this copy, and `[patch.crates-io]` in `apps/desktop-gpui/Cargo.toml`, once a gpui release has both.

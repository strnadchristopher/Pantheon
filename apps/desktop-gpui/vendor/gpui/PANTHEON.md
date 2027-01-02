# gpui 0.2.2, with two fixes

The crates.io release, without its examples. What differs:

`src/elements/text.rs` (`TextLayout::layout`):

- A truncated text keeps its own font runs at every measurement. Before, a narrow first measurement
  shortened them for good, and the end of the text was drawn in the system's default font.
- A text that does not wrap is laid out again when the width it may fill changes, so it ends in `…`
  instead of being cut.

`src/platform/blade/blade_renderer.rs` and the Linux windows (`is_busy`):

- A frame is skipped while the GPU still draws the last one, and asked for again at the next refresh.
  Before, the window's thread waited for the GPU inside the draw, so another program that kept the GPU
  busy froze the whole window, typing included.

Drop this copy, and `[patch.crates-io]` in `apps/desktop-gpui/Cargo.toml`, once a gpui release has all of them.

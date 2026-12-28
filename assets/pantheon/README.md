# Pantheon README media

## Provenance

- The README uses the native desktop’s `pantheon-wordmark-on-light-master.png` and `pantheon-wordmark-on-dark-master.png` directly.

- `mascot.png`: supplied Pantheon mascot, resized to 640 × 640 and optimized as PNG. The source is the user's `Pantheon_Mascot_Pure_Black_and_White` input. No mascot identity was redrawn for this file.
- `hero.webp`, `liveness.webp`, `janitor.webp`, `talk-like-me.webp`, `measured.webp`, `conclave.webp`: Pantheon 1.0 paintings generated with the configured `image_generate` tool (GPT Image 2). They're old-master oil paintings in a gothic, cosmic-horror style. The hero's title is typeset afterward in Cinzel and Cormorant Garamond (SIL OFL), not generated. These are conceptual illustrations, not screenshots or evidence of runtime behavior. Each was checked with `vision_analyze` for garbled glyphs and generation defects.
- `desktop-home.webp`, `desktop-board.webp`, `desktop-thread.webp`, `desktop-sidebar.webp`: captures of the native GPUI desktop at 2x, running its synthetic fixture on a virtual display. The projects, agents, chats and pull request are invented, and no model was running. The app's transparent window is laid over the maintainer's desktop wallpaper, blurred behind the window the way a compositor does it.


The existing repository MIT license and Nous Research attribution are unchanged. The illustrations are AI-generated; this note makes no claim that model output confers exclusive rights.

## Verification

- Every generated illustration, the mascot, and every screenshot was inspected with `vision_analyze`. No garbled lettering or material generation artifacts were found. Screenshots were checked for private data; only fixture content was visible.
- Optimized images were decoded and measured. All are below 600,000 bytes. Images use descriptive alt text and relative README paths.
- README local asset links and Markdown structure were checked. The root license is unchanged.

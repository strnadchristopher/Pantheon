# Pantheon README media

## Provenance

- `masthead.png`: the Oracle portrait beside the native desktop’s `pantheon-wordmark-on-light-master.png`, composited on white for both GitHub themes.

- `oracle.png`: three-quarter portrait redrawn with GPT Image 2 from the first Oracle illustration, which used `mascot.png` as the monochrome reference. The eclipse, slit-pupil circlet and curling hair are a new illustration. Converted to grayscale and resized to 768 × 768. The original mascot is retained below.

- `mascot.png`: supplied Pantheon mascot, resized to 640 × 640 and optimized as PNG. The source is the user's `Pantheon_Mascot_Pure_Black_and_White` input. No mascot identity was redrawn for this file.
- `hero.webp`, `liveness.webp`, `janitor.webp`, `talk-like-me.webp`, `measured.webp`, `conclave.webp`: Pantheon 1.0 paintings generated with the configured `image_generate` tool (GPT Image 2). They're old-master oil paintings in a gothic, cosmic-horror style. The hero's title is typeset afterward in Cinzel and Cormorant Garamond (SIL OFL), not generated. These are conceptual illustrations, not screenshots or evidence of runtime behavior. Each was checked with `vision_analyze` for garbled glyphs and generation defects.
- `launch-review.webp`: GPUI screenshot from the session canvas acceptance journey on the frame-pacing branch. All sessions, quotas and checklist entries are synthetic. Converted to WebP without changing the layout.
- `desktop-native.webp`: optimized copy of the supplied `rail-native-complete.png` application capture of the native GPUI desktop. It shows a scripted parity fixture with a mock model, not private user conversations or live inference. (Its Electron counterpart was removed with the Electron client.)


The existing repository MIT license and Nous Research attribution are unchanged. The illustrations are AI-generated; this note makes no claim that model output confers exclusive rights.

## Verification

- Every generated illustration, the mascot, and both source screenshots were inspected with `vision_analyze`. No garbled lettering or material generation artifacts were found. Screenshots were checked for private data; only fixture content was visible.
- Optimized images were decoded and measured. All are below 600,000 bytes. Images use descriptive alt text and relative README paths.
- README local asset links and Markdown structure were checked. The root license is unchanged.

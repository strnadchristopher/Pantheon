# Pantheon README media

## Provenance

- `mascot.png`: supplied Pantheon mascot, resized to 640 × 640 and optimized as PNG. The source is the user's `Pantheon_Mascot_Pure_Black_and_White` input. No mascot identity was redrawn for this file.
- `hero.webp`, `liveness.webp`, `janitor.webp`, `talk-like-me.webp`, `measured.webp`, `conclave.webp`: Pantheon 1.0 paintings generated with the configured `image_generate` tool (GPT Image 2). They're old-master oil paintings in a gothic, cosmic-horror style. The hero's title is typeset afterward in Cinzel and Cormorant Garamond (SIL OFL), not generated. These are conceptual illustrations, not screenshots or evidence of runtime behavior. Each was checked with `vision_analyze` for garbled glyphs and generation defects.
- `desktop-electron.webp`, `desktop-native.webp`: optimized copies of the supplied `rail-electron-complete.png` and `rail-native-complete.png` application captures. They show a scripted parity fixture with a mock model, not private user conversations or live inference. Native GPUI remains in progress on Linux.
- `video-poster.webp`: generated hero art with deterministically typeset copy.
- `pantheon-explainer.mp4`: rendered from a seven-scene HyperFrames HTML composition. Text and measurements come from the supplied brief. No fabricated product screens are used.

The existing repository MIT license and Nous Research attribution are unchanged. The illustrations are AI-generated; this note makes no claim that model output confers exclusive rights.

## Video and editability

54 seconds · 1920 × 1080 · 30 fps · H.264 MP4. The video is **silent**: the HyperFrames music catalog required a HeyGen login, which was not present. No narration was requested. On-screen text carries the explanation. Audio loudness and sync checks therefore do not apply.

`video-source.zip` holds the editable HTML composition, scene files, project settings, brief, specification, storylines, and review notes. To edit it:

1. Extract the archive into an empty project directory.
2. Create `assets/` there and copy the PNG/WebP files from this directory into it.
3. With Node.js 22.19 or later, run `npx hyperframes preview` in that project. The HyperFrames desktop app also supports continuing edits; the preview's **Edit with Framey** action opens it.
4. Run `npx hyperframes check --json`, inspect snapshots, then render with `npx hyperframes render --quality delivery --video-frame-format png --output pantheon-explainer.mp4`.

Desktop app: <https://hyperframes.studio/studio/download?os=deb&src=cli>.

## Verification

- Every generated illustration, the mascot, both source screenshots, and the typeset poster were inspected with `vision_analyze`. No garbled lettering or material generation artifacts were found. Screenshots were checked for private data; only fixture content was visible.
- Optimized images were decoded and measured. All are below 600,000 bytes. Images use descriptive alt text and relative README paths.
- HyperFrames 0.10.23: lint, runtime, layout, and contrast checks passed with zero errors. All 33 sampled contrast checks passed. Craft warnings remain for silence and deliberate reading holds, not clipped or unreadable type.
- A 44-frame pre-render review covered scene starts, midpoints, and five frames around every cut. The beat and representative transition sheets were visually inspected. The voice-art wipe is intentional and finishes within one second.
- The final MP4 is checked separately from the composition: ffprobe for dimensions, frame rate, duration and streams; full FFmpeg decode; blackdetect; decoded-frame contact sheet spanning the opening, every scene, transitions, and closing frame.
- README local asset links, Markdown structure, and `git diff --check` are checked before commit. The root license is unchanged. A local Markdown preview is a layout check, not a claim of having published or rendered on GitHub.

See the final verification report, `verification.json`, for measured output metadata. No release, push, or remote publication was performed.

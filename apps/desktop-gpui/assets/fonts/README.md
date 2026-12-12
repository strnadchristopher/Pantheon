These editor faces derive from the bundled `MonaSans.ttf` in this directory.
They are bundled so Linux and Windows do not depend on installed font families.

`Pantheon Editor` is Mona Sans instantiated at 400 and 700, with a slanted 400
face for italic. The derived family is renamed to respect the source's reserved
font name. `JetBrains Mono` is the original regular face unwrapped from its upstream WOFF2.
Both families use the SIL Open Font License; the complete licenses are here.

Regenerate explicitly with `python apps/desktop-gpui/scripts/editor_fonts.py`
in an environment with fontTools and Brotli. This is not a build dependency.

`Geist` and `Geist Mono` (Vercel, v1.10.0) are the UI and composer faces, bundled as
static weights (Geist 400/500/600/700 + italic, Geist Mono 400/500) from the
official release. SIL Open Font License: `Geist-OFL.txt`.

"""Build static editor faces from the repository's existing OFL fonts.

Run explicitly when updating source fonts; this is not a build dependency.
"""
from pathlib import Path


def build():
    from fontTools.ttLib import TTFont
    from fontTools.varLib.instancer import instantiateVariableFont
    from fontTools.pens.recordingPen import DecomposingRecordingPen
    from fontTools.pens.transformPen import TransformPen
    from fontTools.pens.ttGlyphPen import TTGlyphPen
    root = Path(__file__).resolve().parents[1]
    source = root.parent / 'desktop/src/fonts'
    destination = root / 'assets/fonts'
    destination.mkdir(exist_ok=True)
    for style, weight, italic in [('Regular', 400, False), ('Bold', 700, False), ('Italic', 400, True)]:
        font = instantiateVariableFont(TTFont(source / 'MonaSans.ttf'), {'wght': weight, 'wdth': 100}, inplace=True)
        if italic:
            glyphs = font.getGlyphSet()
            outlines = {}
            for name in font.getGlyphOrder():
                recording = DecomposingRecordingPen(glyphs)
                glyphs[name].draw(recording)
                pen = TTGlyphPen(None)
                recording.replay(TransformPen(pen, (1, 0, 0.2, 1, 0, 0)))
                outlines[name] = pen.glyph()
            font['glyf'].glyphs = outlines
            font['post'].italicAngle = -11.3
            font['hhea'].caretSlopeRise, font['hhea'].caretSlopeRun = 1000, 200
        font['OS/2'].usWeightClass = weight
        font['OS/2'].fsSelection = (1 if italic else 32 if weight == 700 else 64)
        font['head'].macStyle = (2 if italic else 1 if weight == 700 else 0)
        for identifier, value in {1: 'Pantheon Editor', 2: style, 4: f'Pantheon Editor {style}', 6: f'PantheonEditor-{style}', 16: 'Pantheon Editor', 17: style}.items():
            font['name'].setName(value, identifier, 3, 1, 0x409)
            font['name'].setName(value, identifier, 1, 0, 0)
        font.save(destination / f'PantheonEditor-{style}.ttf')
    mono = TTFont(source / 'JetBrainsMono-Regular.woff2')
    mono.flavor = None
    mono.save(destination / 'JetBrainsMono-Regular.ttf')
    (destination / 'MonaSans-OFL.txt').write_bytes((source / 'MonaSans-OFL.txt').read_bytes())
    copyright_text = mono['name'].getDebugName(0) or ''
    license_body = '\n'.join((source / 'MonaSans-OFL.txt').read_text().splitlines()[1:])
    (destination / 'JetBrainsMono-OFL.txt').write_text(copyright_text + '\n' + license_body + '\n')



if __name__ == '__main__':
    build()

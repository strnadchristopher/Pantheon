"""The compiled appearance settings' controls and saved-map contract, in Python.

This separate proof surface keeps its own preferences; it does not override the
compiled plugin's sidebar decoration. Both plugins can be enabled together.
"""
from hermes_cli.native_plugin_ui import View, Action, Node, Effect, column, heading, node, button, text, save, local

COLORS = ['#ef4444', '#f97316', '#eab308', '#22c55e', '#14b8a6', '#3b82f6', '#8b5cf6', '#ec4899']
GLYPHS = ['circle-filled', 'star-full', 'heart', 'lightbulb', 'beaker', 'rocket', 'zap', 'flame',
          'book', 'bookmark', 'bug', 'gear', 'tools', 'terminal', 'database', 'cloud', 'globe', 'law',
          'pulse', 'shield', 'wand', 'sparkle', 'note', 'piano']


def register(ctx):
    pass


def load(view: View) -> list[Effect]:
    sid = view['session']
    return [local('color', view['saved'].get('colors', {}).get(sid)),
            local('glyph', view['saved'].get('glyphs', {}).get(sid, 'circle-filled')),
            local('custom', view['saved'].get('colors', {}).get(sid, ''))]


def render(view: View) -> Node:
    sid = view['session']
    if not sid:
        return text('select-session', 'Select a session to change its appearance')
    color = view['local'].get('color', view['saved'].get('colors', {}).get(sid))
    glyph = view['local'].get('glyph', view['saved'].get('glyphs', {}).get(sid, 'circle-filled'))
    colors = [node(f'color/{i}', {'Swatch': {'color': int(c[1:], 16), 'selected': color == c}}, c,
                   action={'name': 'color', 'value': {'payload': c, '_local': {'color': c}, '_patches': {f'color/{j}': {'kind': {'Swatch': {'color': int(other[1:], 16), 'selected': other == c}}} for j, other in enumerate(COLORS)}}}) for i, c in enumerate(COLORS)]
    choices = [node(g, {'Check': g == glyph}, g.replace('-', ' ').capitalize(), icon=g,
                    action={'name': 'glyph', 'value': {'payload': g, '_local': {'glyph': g}, '_patches': {choice: {'kind': {'Check': choice == g}} for choice in GLYPHS}}}) for g in GLYPHS]
    return column('appearance', heading('title', 'Session appearance'),
                  node('colors', 'Row', children=colors),
                  node('custom', {'Input': {'value': view['local'].get('custom', color or ''), 'multiline': False}}, 'Custom color (#RRGGBB)',
                       action={'name': 'custom-color', 'value': None}),
                  column('glyphs', *[node(f'glyph-row/{i}', 'Row', children=choices[i:i + 4])
                                     for i in range(0, len(choices), 4)]),
                  button('default', 'Use default dot and color', 'reset'))


def act(view: View, action: Action) -> list[Effect]:
    sid = view['session']
    if action['name'] == 'reset':
        return [save(k, {s: v for s, v in view['saved'].get(k, {}).items() if s != sid}) for k in ['colors', 'glyphs']] + [local('color', None), local('glyph', 'circle-filled'), local('custom', '')]
    key = 'glyphs' if action['name'] == 'glyph' else 'colors'
    value = action['value'].get('payload') if isinstance(action['value'], dict) else action['value']
    if action['name'] == 'custom-color':
        value = action['value']['value']
    if key == 'colors' and (len(value) != 7 or value[0] != '#' or any(c not in '0123456789abcdefABCDEF' for c in value[1:])):
        return [local('custom', value)]
    if key == 'glyphs' and value not in GLYPHS:
        raise ValueError('Unknown glyph')
    return [save(key, {**view['saved'].get(key, {}), sid: value}), local('glyph' if key == 'glyphs' else 'color', value)] + ([local('custom', value)] if key == 'colors' else [])

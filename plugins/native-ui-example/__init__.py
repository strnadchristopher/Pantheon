"""An ordinary agent plugin with a native desktop UI, no Rust or app rebuild."""
from hermes_cli.native_plugin_ui import View, Action, Effect, Node, column, heading, text, button, check, node, save, local, add, template, json_view


def register(ctx):
    """Agent registration is independent of native UI discovery."""


def load(view: View) -> list[Effect]:
    return [local("count", view["saved"].get("count", 0)), local("quiet", view["saved"].get("quiet", False))]


def poll(view: View) -> list[Effect]:
    return load(view)


def render(view: View) -> Node:
    count = int(view['local'].get('count', view['saved'].get('count', 0)))
    if view['surface'] == 'status':
        return column('status', button('observatory-status', f'Observatory · {count}', 'open', icon='eye'))
    if view['surface'] == 'settings':
        quiet = view['local'].get('quiet', view['saved'].get('quiet', False))
        return column('settings', heading('title', 'Observatory settings'),
                      text('meta', 'Preferences stay with this plugin and profile.'),
                      check('quiet', 'Quiet updates', quiet, 'quiet', optimistic={'quiet': not quiet}))
    return column('observatory', heading('title', 'Observatory'),
                  text('meta', 'A Python plugin, rendered with native controls.'),
                  node('count', 'Metric', f'{count} checks recorded'),
                  button('record', 'Record a check', 'record', count + 1,
                         icon='check', optimistic={'count': add()}, patches={'count': {'text': template('{count} checks recorded')}}),
                  button('reset-count', 'Reset count', 'record', 0, icon='retry', optimistic={'count': 0},
                         patches={'count': {'text': '0 checks recorded'}}),
                  text('detail', 'The page, pane and status share profile-scoped preferences.'),
                  json_view('record-data', {'checks': count, 'quiet': view['saved'].get('quiet', False)}))


def act(view: View, action: Action) -> list[Effect]:
    if action['name'] == 'record':
        return [save('count', int(view['local'].get('count', action['value']['payload'])))]
    if action['name'] == 'quiet':
        return [save('quiet', bool(view['local'].get('quiet')))]
    if action['name'] == 'open':
        return [{'kind': 'open', 'surface': 'pane'}]
    raise ValueError('Unknown observatory action')

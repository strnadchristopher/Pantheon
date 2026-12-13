"""Native Home entry, accepted-send timing and running controls, via real input."""
from parity_driver import require


def exercise_home(window, out):
    from shell_acceptance import set_appearance, shell_hover, shell_shot
    frame = window.wait(lambda f: any(n.startswith('bot-chat-identity/') for n in f['anchors']),
                        'Home did not get a distinct header')
    identities = [n for n in frame['anchors'] if n.startswith('bot-chat-identity/')]
    require(len(identities) == 1, 'Home decoration leaked onto a regular chat')
    key = identities[0].split('/')[-1]
    blank = next(n for n in frame['anchors'] if n.startswith('tile-close-') and n != 'tile-close-' + key)
    window.click(blank)
    window.state(home=True, tabs=1)
    set_appearance(window, 'Dark', False)
    window.click('draft')
    window.ids.type_ascii('Show me what we worked on today.')
    window.state(draft='Show me what we worked on today.')
    shell_hover(window, 'send', settle=.22)
    window.png(out / 'home.png')
    window.ids.key('a', 'Control_L')
    window.ids.type_ascii('fixture hold')
    window.state(draft='fixture hold')
    hold = window.observe.with_suffix('.strike-ms')
    hold.write_text('160', encoding='utf-8')
    try:
        window.click('send')
        window.state(running=True, draft='')
        shell_shot(window, out, 'home-release')
    finally:
        hold.unlink(missing_ok=True)
    window.click('draft')
    window.ids.type_ascii('Include the open pull requests too.')
    window.state(draft='Include the open pull requests too.', running=True)
    shell_hover(window, 'send', settle=.2)
    window.png(out / 'home-steer.png')
    window.ids.key('a', 'Control_L')
    window.ids.key('BackSpace')
    window.state(draft='')
    window.click('stop')
    window.state(running=False, interrupting=False)
    print('Home and action seals passed', flush=True)

"""Rendered round-three transcript checks through the real pointer entry points."""
import json
import time
from parity_driver import apply_rect, require
from transcript_acceptance import move_to, wheel, scroll_under_top


def select(window, sid, single=True):
    if single:
        from shell_acceptance import reset_journey_chat
        reset_journey_chat(window)
    window.ids.move_in_client(window.window, 150, 400)
    wheel(window, 100)
    window.click('stored:' + sid)
    window.wait(lambda f: f['state']['session'] == sid and not f['state']['refreshing'], 'transcript specimen did not hydrate')
    if single and window.read()['state']['tabs'] > 1:
        frame = window.wait(lambda f: len([k for k in f['anchors'] if k.startswith('tile-close-')]) == f['state']['tabs'], 'tile headers did not settle')
        original = min((k for k in frame['anchors'] if k.startswith('tile-close-')), key=lambda k: apply_rect(frame['anchors'][k])[0])
        window.click(original)
        window.state(tabs=1)
    time.sleep(.25)


def capture(window, out, name):
    window.ids.move(0, 0)
    time.sleep(.25)
    window.png(out / (name + '.png'))
    (out / (name + '.json')).write_text(json.dumps(window.read()))


def transcript_details_journey(window, out):
    from shell_acceptance import set_appearance, reset_journey_chat
    set_appearance(window, 'Dark', False)
    for kind in ('terminal', 'file', 'search', 'generic', 'failed', 'running'):
        select(window, 'transcript-' + kind)
        capture(window, out, 'transcript-tool-' + kind + '-collapsed')
        window.click('transcript-tool/' + kind)
        window.wait(lambda f: 'transcript-tool-body/' + kind in f['anchors'], 'expanded tool body did not paint')
        time.sleep(.3)
        if kind == 'search':
            window.click('transcript-field/matches')
            time.sleep(.2)
            window.click('transcript-field/0')
            time.sleep(.2)
        if kind == 'generic':
            window.click('transcript-field/metadata')
            time.sleep(.2)
        capture(window, out, 'transcript-tool-' + kind)
        if kind == 'terminal':
            before = window.read()['state']
            move_to(window, 'transcript-tool-body/terminal')
            wheel(window, 95, up=False)
            time.sleep(.2)
            after = window.read()['state']
            require((before['transcriptScrollItem'], before['transcriptScrollOffset']) ==
                    (after['transcriptScrollItem'], after['transcriptScrollOffset']), 'tool wheel leaked into transcript at bottom')
            capture(window, out, 'transcript-tool-scrolled')
            wheel(window, 120)
            time.sleep(.2)
            after = window.read()['state']
            require((before['transcriptScrollItem'], before['transcriptScrollOffset']) ==
                    (after['transcriptScrollItem'], after['transcriptScrollOffset']), 'tool wheel leaked into transcript at top')
            window.click('transcript-tool-raw/terminal')
            time.sleep(.3)
            capture(window, out, 'transcript-tool-raw')
            window.click('transcript-tool-copy/terminal')
            window.click('draft')
            window.ids.key('v', 'Control_L')
            window.wait(lambda f: 'synthetic-crate-69' in f['state']['draft'] and '"arguments"' in f['state']['draft'], 'Copy did not retain the complete tool payload')
            window.ids.key('a', 'Control_L')
            window.ids.key('BackSpace')
        if kind == 'generic':
            set_appearance(window, 'Walglass', True)
            capture(window, out, 'transcript-tool-generic-glass')
            set_appearance(window, 'Dark', False)

    select(window, 'transcript-thinking')
    capture(window, out, 'transcript-thinking-collapsed')
    window.click('transcript-thinking')
    capture(window, out, 'transcript-thinking-expanded')
    # Actual live reasoning deltas, not a snapshot pretending to be running.
    hold = window.private.parent / 'transcript-thinking.hold'
    hold.touch()
    window.click('draft')
    window.ids.type_ascii('fixture transcript thinking')
    window.ids.key('Return')
    try:
        window.wait(lambda f: 'transcript-thinking-live' in f['anchors'], 'reasoning delta did not create a live row')
        roles = [row[0] for row in window.read()['state']['messages']]
        require(roles[-2:] == ['user', 'assistant'], 'live reasoning appeared before its admitted user row')
        window.click('transcript-thinking-live')
        capture(window, out, 'transcript-thinking-live')
    finally:
        hold.unlink(missing_ok=True)
    window.wait(lambda f: not f['state']['running'] and not f['state']['refreshing'], 'reasoning stream did not settle')
    select(window, 'transcript-polish')
    for look, appearance, glass in [('dark', 'Dark', False), ('glass', 'Walglass', True)]:
        set_appearance(window, appearance, glass)
        scroll_under_top(window)
        capture(window, out, 'transcript-top-fade-' + look)
        left, top, right, bottom = apply_rect(window.read()['anchors']['chat'])
        window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
        for _ in range(25):
            wheel(window, 40)
            time.sleep(.08)
            if 'transcript-top-fade' not in window.read()['anchors']:
                break
        require('transcript-top-fade' not in window.read()['anchors'], 'fade appeared at the top of history')
        capture(window, out, 'transcript-top-fade-' + look + '-at-top')
        if 'transcript-bottom' in window.read()['anchors']:
            window.click('transcript-bottom')
            time.sleep(.4)
    select(window, 'transcript-file')
    window.click('transcript-tool/file')
    time.sleep(.3)
    window.ids.key('Return', 'Control_L', 'Alt_L')
    window.ids.key('Return', 'Control_L', 'Alt_L')
    time.sleep(.5)
    window.click('layout-columns')
    select(window, 'transcript-file', single=False)
    capture(window, out, 'transcript-narrow')
    reset_journey_chat(window)

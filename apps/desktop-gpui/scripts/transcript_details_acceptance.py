"""Rendered round-three transcript checks through the real pointer entry points."""
import json
from itertools import pairwise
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


def assert_list_geometry(window):
    prefixes = ('Inspect frame', 'Verify bold', 'Confirm scroll', 'Virtualized ListState',
                'Parsed markdown', 'Typewriter reveal', 'Scrolling past')
    items = sorted((apply_rect(v) for k, v in window.read()['anchors'].items()
                    if k.startswith('transcript-text/') and
                    isinstance(v.get('text'), dict) and
                    v['text'].get('value', '').startswith(prefixes)), key=lambda rect: rect[1])
    for above, below in pairwise(items):
        require(above[3] <= below[1] + 1, f'wrapped markdown list items overlap: {above} / {below}')


def open_praxis(window, anchor):
    """Thinking and tool rows live in the right sidebar's Praxis view now."""
    window.click(anchor)
    window.wait(lambda f: 'praxis-view' in f['anchors'] and 'rightbar-close' in f['anchors'], 'Praxis view did not open')
    time.sleep(.35)


def process_spill_journey(window, out):
    from shell_acceptance import set_appearance
    set_appearance(window, 'Dark', False)
    select(window, 'process-spill')
    def check(name, expanded=False):
        capture(window, out, name)
        frame = window.read()
        anchors = frame['anchors']
        rect = lambda key: apply_rect(anchors[key])
        report = rect('activity-result')
        reply = rect('transcript-message/1')
        widget = rect('praxis-widget/3')
        followup = rect('transcript-text/3-0')
        require(reply[3] <= report[1], f'report overlaps reply: {reply} / {report}')
        require((report[3] - report[1] > 100) == expanded, 'report disclosure did not settle')
        require(report[3] <= widget[1] and widget[3] <= followup[1], 'Praxis overlaps adjacent rows')
        require(followup[3] <= rect('composer')[1], 'composer covers reply')
        require([k for k in anchors if k.startswith('queued-preview/')] == ['queued-preview/0'],
                'expected only the human queue preview')
        require(rect('queued-preview/0')[3] - rect('queued-preview/0')[1] <= 19, 'queue grew beyond one line')

    check('process-chat')
    open_praxis(window, 'praxis-status/3')
    check('process-praxis')
    window.click('activity-result')
    check('process-report', expanded=True)
    move_to(window, 'activity-result')
    wheel(window, 36, up=False)
    check('process-report-end', expanded=True)
    window.click('activity-result', from_edge=(100, 16))
    window.click('rightbar-close')
    window.wait(lambda f: 'rightbar-panel' not in f['anchors'], 'Praxis did not close')
    window.resize('narrow')
    check('process-narrow')
    window.resize('wide')
    check('process-restored')


def praxis_journey(window, out):
    from shell_acceptance import set_appearance
    for look, appearance, glass in [('dark', 'Dark', False), ('glass', 'Walglass', True), ('light', 'Light', False)]:
        set_appearance(window, appearance, glass)
        select(window, 'transcript-file')
        require('praxis-widget/1' in window.read()['anchors'], 'tool run did not draw a Praxis widget')
        require('transcript-tool/file' not in window.read()['anchors'], 'tool row still listed in the transcript')
        capture(window, out, 'praxis-widget-' + look)
    set_appearance(window, 'Dark', False)
    # Clicking the status line opens the run.
    open_praxis(window, 'praxis-status/1')
    require('transcript-tool/file' in window.read()['anchors'], 'Praxis view is missing the tool row')
    capture(window, out, 'praxis-view-dark')
    set_appearance(window, 'Walglass', True)
    capture(window, out, 'praxis-view-glass')
    set_appearance(window, 'Dark', False)
    window.click('rightbar-close')
    # A long run wraps its pills into even lines rather than slivers.
    select(window, 'praxis-many')
    frame = window.read()
    pills = [apply_rect(v) for k, v in frame['anchors'].items() if k.startswith('praxis-pill/')]
    require(len(pills) == 48, f'expected 48 pills, saw {len(pills)}')
    lines = sorted({round(rect[1]) for rect in pills})
    widths = [rect[2] - rect[0] for rect in pills]
    require(len(lines) >= 2, 'a 48-step run did not wrap its pills')
    require(min(widths) >= 21, f'pills got too narrow: {min(widths):.1f}px')
    capture(window, out, 'praxis-widget-wrapped')
    # A pill opens the view on that exact step.
    open_praxis(window, 'praxis-pill/33')
    require('praxis-step/33' in window.read()['anchors'], 'pill did not reveal its step')
    capture(window, out, 'praxis-view-step')
    window.click('rightbar-close')


def transcript_details_journey(window, out):
    from shell_acceptance import set_appearance, reset_journey_chat
    set_appearance(window, 'Dark', False)
    praxis_journey(window, out)
    for kind in ('terminal', 'file', 'search', 'generic', 'failed', 'running'):
        select(window, 'transcript-' + kind)
        capture(window, out, 'transcript-tool-' + kind + '-collapsed')
        open_praxis(window, 'praxis-pill/1')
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
        if kind == 'file':
            move_to(window, 'transcript-tool-body/file')
            wheel(window, 12, up=False)
            capture(window, out, 'transcript-tool-file-diff')
        if kind == 'terminal':
            before = window.read()['state']
            move_to(window, 'transcript-tool-body/terminal')
            viewport = apply_rect(window.read()['anchors']['transcript-tool-body/terminal'])
            body_position = (round((viewport[0] + viewport[2]) / 2), round((viewport[1] + viewport[3]) / 2))
            wheel(window, 95, up=False)
            time.sleep(.2)
            after = window.read()['state']
            require((before['transcriptScrollItem'], before['transcriptScrollOffset']) ==
                    (after['transcriptScrollItem'], after['transcriptScrollOffset']), 'tool wheel leaked into transcript at bottom')
            capture(window, out, 'transcript-tool-scrolled')
            # The content probe moves with the inner scroller. Return to the
            # viewport's original screen position to test its upper limit.
            window.ids.move_in_client(window.window, *body_position)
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
    open_praxis(window, 'praxis-pill/1')
    capture(window, out, 'transcript-thinking-collapsed')
    window.click('transcript-thinking')
    capture(window, out, 'transcript-thinking-expanded')
    set_appearance(window, 'Walglass', True)
    capture(window, out, 'transcript-thinking-expanded-glass')
    set_appearance(window, 'Dark', False)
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
        live = len(roles) - 1
        require(f'praxis-widget/{live}' in window.read()['anchors'], 'live thinking drew no Praxis widget')
        capture(window, out, 'praxis-widget-live')
        window.click('transcript-thinking-live')
        capture(window, out, 'transcript-thinking-live')
    finally:
        hold.unlink(missing_ok=True)
    window.wait(lambda f: not f['state']['running'] and not f['state']['refreshing'], 'reasoning stream did not settle')
    window.click('rightbar-close')
    select(window, 'transcript-polish')
    for look, appearance, glass in [('dark', 'Dark', False), ('glass', 'Walglass', True)]:
        set_appearance(window, appearance, glass)
        scroll_under_top(window)
        assert_list_geometry(window)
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
    window.click('draft')
    time.sleep(.3)
    window.ids.key('Return', 'Control_L', 'Alt_L')
    window.ids.key('Return', 'Control_L', 'Alt_L')
    time.sleep(.5)
    select(window, 'transcript-file', single=False)
    window.click('layout-columns')
    window.ids.key('d', 'Control_L')
    window.wait(lambda f: 'show-sidebar' in f['anchors'], 'sidebar did not close for three narrow columns')
    time.sleep(.25)
    left, top, right, bottom = apply_rect(window.read()['anchors']['chat'])
    window.ids.move_in_client(window.window, round(left + 4), round((top + bottom) / 2))
    wheel(window, 80)
    frame = window.read()
    closes = [apply_rect(v) for k, v in frame['anchors'].items() if k.startswith('tile-close-')]
    require(len(closes) == 3 and max(r[1] for r in closes) - min(r[1] for r in closes) <= 1,
            'narrow specimen did not produce three side-by-side columns')
    capture(window, out, 'transcript-narrow')
    window.click('show-sidebar')
    window.wait(lambda f: 'sidebar' in f['anchors'], 'sidebar did not reopen after narrow capture')
    reset_journey_chat(window)

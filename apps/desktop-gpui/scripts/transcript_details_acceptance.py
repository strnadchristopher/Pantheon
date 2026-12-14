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


def open_tool(window, message, name):
    """A tool's explanation line unfolds its details inline, right under it."""
    window.click(f'tool-line/{message}')
    window.wait(lambda f: f'transcript-tool-body/{name}' in f['anchors'], 'tool line did not unfold its details')
    require('rightbar-panel' not in window.read()['anchors'], 'a tool line opened a sidebar')
    time.sleep(.35)


def fold_tool(window, message, name):
    window.click(f'tool-line/{message}')
    window.wait(lambda f: f'transcript-tool-body/{name}' not in f['anchors'], 'a second click did not fold the details')
    time.sleep(.2)


def set_expand_thinking(window, on, out=None):
    """Settings › General › Expand thinking, through its real toggle."""
    window.click('sidebar-settings')
    window.state(overlay='appearance')
    window.click('settings-tab-1')
    window.state(settingsTab=1)
    window.wait(lambda f: 'setting-expand-thinking' in f['anchors'], 'Expand thinking toggle is missing')
    if window.read()['state']['activityStack']['expandThinking'] != on:
        window.click('setting-expand-thinking')
        window.wait(lambda f: f['state']['activityStack']['expandThinking'] == on, 'Expand thinking did not toggle')
    time.sleep(.2)
    if out is not None:
        capture(window, out, 'settings-expand-thinking-' + ('on' if on else 'off'))
    window.ids.key('Escape')
    window.ready()
    time.sleep(.2)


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
        thinking = rect('transcript-thinking')
        followup = rect('transcript-text/3-0')
        require(reply[3] <= report[1], f'report overlaps reply: {reply} / {report}')
        require((report[3] - report[1] > 100) == expanded, 'report disclosure did not settle')
        require(report[3] <= thinking[1] and thinking[3] <= followup[1], 'the thinking row overlaps adjacent rows')
        require('praxis-dock' not in anchors and 'rightbar-praxis' not in anchors, 'the removed dock or tab came back')
        require(followup[3] <= rect('composer')[1], 'composer covers reply')
        require([k for k in anchors if k.startswith('queued-preview/')] == ['queued-preview/0'],
                'expected only the human queue preview')
        require(rect('queued-preview/0')[3] - rect('queued-preview/0')[1] <= 19, 'queue grew beyond one line')

    check('process-chat')
    window.click('activity-result')
    check('process-report', expanded=True)
    move_to(window, 'activity-result')
    wheel(window, 36, up=False)
    check('process-report-end', expanded=True)
    window.click('activity-result', from_edge=(100, 16))
    window.resize('narrow')
    check('process-narrow')
    window.resize('wide')
    check('process-restored')


def tool_lines(frame):
    return {k: v for k, v in frame['anchors'].items() if k.startswith('tool-line/')}


def steps_journey(window, out):
    from shell_acceptance import set_appearance
    for look, appearance, glass in [('dark', 'Dark', False), ('glass', 'Walglass', True), ('light', 'Light', False)]:
        set_appearance(window, appearance, glass)
        select(window, 'transcript-file')
        lines = tool_lines(window.read())
        require(list(lines) == ['tool-line/1'], f'expected one tool line, saw {list(lines)}')
        summary = lines['tool-line/1']['text']['summary']
        require(summary == 'Read release.rs', f'tool line reads {summary!r}')
        require('transcript-tool-body/file' not in window.read()['anchors'], 'tool details open before a click')
        capture(window, out, 'tool-line-' + look)
    set_appearance(window, 'Dark', False)
    # A click unfolds the call's details inline; a second click folds them.
    open_tool(window, 1, 'file')
    require(tool_lines(window.read())['tool-line/1']['text']['open'], 'the open line does not say so')
    capture(window, out, 'tool-line-open-dark')
    set_appearance(window, 'Walglass', True)
    capture(window, out, 'tool-line-open-glass')
    set_appearance(window, 'Dark', False)
    fold_tool(window, 1, 'file')
    # A long run: thinking, then one line per call, stacked without overlap.
    select(window, 'steps-many')
    frame = window.read()
    lines = tool_lines(frame)
    require(len(lines) >= 12, f'a 47-call run drew only {len(lines)} tool lines')
    rects = sorted((apply_rect(v) for v in lines.values()), key=lambda r: r[1])
    for above, below in pairwise(rects):
        require(above[3] <= below[1] + 1, f'tool lines overlap: {above} / {below}')
    summaries = [v['text']['summary'] for v in lines.values()]
    require(not any('cargo' in s or 'release_ready' in s or 'checklist' in s for s in summaries),
            f'a raw command or query leaked into a line: {summaries}')
    if 'tool-line/33' in lines:  # call 31, after the user row and the thinking row
        require(lines['tool-line/33']['text']['summary'].startswith("Couldn't"), 'the failed call does not read as failed')
    capture(window, out, 'tool-lines-long-run')


def transcript_details_journey(window, out):
    from shell_acceptance import set_appearance, reset_journey_chat
    set_appearance(window, 'Dark', False)
    steps_journey(window, out)
    for kind in ('terminal', 'file', 'search', 'generic', 'failed', 'running'):
        select(window, 'transcript-' + kind)
        capture(window, out, 'transcript-tool-' + kind + '-collapsed')
        open_tool(window, 1, kind)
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

    def thinking_text(frame):
        return [k for k in frame['anchors'] if k.startswith('transcript-thinking-text/')]

    select(window, 'transcript-thinking')
    require(not thinking_text(window.read()), 'thinking is open with Expand thinking off')
    capture(window, out, 'transcript-thinking-collapsed')
    window.click('transcript-thinking')
    window.wait(lambda f: thinking_text(f), 'a click did not open the thinking')
    capture(window, out, 'transcript-thinking-expanded')
    set_appearance(window, 'Walglass', True)
    capture(window, out, 'transcript-thinking-expanded-glass')
    set_appearance(window, 'Dark', False)
    window.click('transcript-thinking')
    window.wait(lambda f: not thinking_text(f), 'a second click did not fold the thinking')
    # The setting opens every row at once, and resets the rows the reader flipped.
    set_expand_thinking(window, True, out)
    window.wait(lambda f: thinking_text(f), 'Expand thinking did not open the row')
    capture(window, out, 'transcript-thinking-setting-on')
    window.click('transcript-thinking')
    window.wait(lambda f: not thinking_text(f), 'a click did not fold a row the setting opened')
    set_expand_thinking(window, False)
    window.wait(lambda f: not thinking_text(f), 'turning the setting off left the row open')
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
        anchors = window.read()['anchors']
        require('turn-progress' in anchors, 'the composer border shows no progress while the turn runs')
        require('praxis-dock' not in anchors and not thinking_text(window.read()), 'live thinking docked or opened unasked')
        capture(window, out, 'transcript-thinking-live-collapsed')
        window.click('transcript-thinking-live')
        window.wait(lambda f: thinking_text(f), 'live thinking did not open')
        capture(window, out, 'transcript-thinking-live')
    finally:
        hold.unlink(missing_ok=True)
    window.wait(lambda f: not f['state']['running'] and not f['state']['refreshing'], 'reasoning stream did not settle')
    require('turn-progress' not in window.read()['anchors'], 'the progress border outlived the turn')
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

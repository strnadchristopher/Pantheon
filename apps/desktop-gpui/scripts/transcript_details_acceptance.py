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
        require('praxis-dock' not in anchors, 'the removed dock came back')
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


def rect_of(frame, name):
    return apply_rect(frame['anchors'][name])


def reach(window, name):
    """Wheel the chat until `name` can be clicked. A value never holds the wheel."""
    left, top, right, bottom = rect_of(window.read(), 'transcript-viewport')
    window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
    for _ in range(150):
        frame = window.read()
        # Rows out of the list's reach are not painted: they are further down.
        rect = rect_of(frame, name) if name in frame['anchors'] else None
        if rect and rect[1] >= top + 40 and rect[3] <= bottom:
            time.sleep(.15)
            return rect_of(window.read(), name)
        wheel(window, 1, up=bool(rect and rect[1] < top + 40))
        time.sleep(.05)
    require(False, f'{name} never scrolled into view')


def fields(frame):
    """The labelled top-level values, in the order they are painted."""
    found = [k.removeprefix('tool-name/') for k in frame['anchors'] if k.startswith('tool-name/') and k.count('/') == 2]
    return sorted(found, key=lambda k: rect_of(frame, 'tool-name/' + k)[1])


def said(frame, field):
    return frame['anchors']['tool-value/' + field]['text']


def check_fields(window, name, expected):
    """Each value sits right under its name, across the whole width, away from the one before it."""
    frame = window.read()
    require(fields(frame) == expected, f'{name} shows {fields(frame)}, not {expected}')
    body = rect_of(frame, 'transcript-tool-body/' + name)
    previous = None
    for field in expected:
        label, value = rect_of(frame, 'tool-name/' + field), rect_of(frame, 'tool-value/' + field)
        gap = value[1] - label[3]
        require(0 <= gap <= 8, f'{field}: its value is not right below its name: {label} / {value}')
        require(abs(value[0] - body[0]) <= 1 and abs(value[2] - body[2]) <= 1, f'{field} is not full width: {value} in {body}')
        if previous is not None:
            require(label[1] - previous > gap, f'{field}: the name sits closer to the value before it')
        previous = value[3]


def check_no_strip(window):
    """The text box starts where the chat ends."""
    frame = window.read()
    gap = rect_of(frame, 'composer-input-surface')[1] - rect_of(frame, 'transcript-viewport')[3]
    require(0 <= gap <= 1.5, f'{gap} px of nothing between the chat and the text box')


def check_copied(ready, message):
    """What the app put on the private display's clipboard. Read from the display, not pasted:
    the build host's test display can drop modifier keys, and Ctrl+V then types a v."""
    from Xlib import X, display
    connection = display.Display()
    try:
        reader = connection.screen().root.create_window(0, 0, 1, 1, 0, X.CopyFromParent)
        clipboard, utf8 = connection.intern_atom('CLIPBOARD'), connection.intern_atom('UTF8_STRING')
        prop = connection.intern_atom('ACCEPTANCE_COPY')
        text, deadline = None, time.monotonic() + 5
        while time.monotonic() < deadline:
            reader.convert_selection(clipboard, utf8, prop, X.CurrentTime)
            connection.flush()
            time.sleep(.2)
            while connection.pending_events():
                event = connection.next_event()
                if event.type == X.SelectionNotify and event.property != X.NONE:
                    found = reader.get_full_property(prop, utf8)
                    text = bytes(found.value).decode() if found else None
            if text is not None and ready(text):
                return
        require(False, f'{message}: {str(text)[:400]!r}')
    finally:
        connection.close()


def show_call(window, message, name):
    reach(window, f'tool-line/{message}')
    frame = window.read()
    before, top = rect_of(frame, f'tool-line/{message}'), rect_of(frame, 'transcript-viewport')[1]
    # A chat shorter than its view rests on the text box, so there a line can only make room upwards.
    short = 'transcript-message/0' in frame['anchors'] and rect_of(frame, 'transcript-message/0')[1] > top + 30
    open_tool(window, message, name)
    after = rect_of(window.read(), f'tool-line/{message}')
    require(top <= after[1] <= before[1] if short else abs(before[1] - after[1]) <= 1,
            f'opening {name} moved its line: {before} / {after}')


def hide_call(window, message, name):
    reach(window, f'tool-line/{message}')
    fold_tool(window, message, name)


def long_output_journey(window, out):
    from transcript_fixture import TOOL_LOG_LINES
    show_call(window, 2, 'build')
    field, toggle = 'out/output', 'tool-toggle/out/output'
    check_fields(window, 'build', ['in/command', field])
    folded = said(window.read(), field)
    require(folded['part'] == 'Last 12 lines' and folded['value'].endswith(f'object {TOOL_LOG_LINES}')
            and len(folded['value'].splitlines()) == 12, f'a long output is not folded to its end: {folded}')
    capture(window, out, 'tool-output-folded')
    reach(window, toggle)
    line = rect_of(window.read(), 'tool-line/2')
    window.click(toggle)
    frame = window.wait(lambda f: len(said(f, field)['value'].splitlines()) == 2_000, 'the output did not unfold')
    require(said(frame, field)['part'] == 'Last 2,000 of 5,000 lines', 'text that is still cut off does not say so')
    time.sleep(.3)
    require(abs(rect_of(window.read(), 'tool-line/2')[1] - line[1]) <= 1, 'unfolding the output moved the chat')
    capture(window, out, 'tool-output-expanded')
    # The wheel goes to the chat, and the control that folds the output stays in reach.
    left, top, right, bottom = rect_of(window.read(), 'transcript-viewport')
    window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
    wheel(window, 40, up=False)
    time.sleep(.3)
    frame = window.read()
    require(rect_of(frame, 'tool-value/' + field)[1] < top - 400, 'the output kept the wheel from the chat')
    held = rect_of(frame, toggle)
    require(top <= held[1] and held[3] <= bottom, f'folding the output is out of reach: {held}')
    capture(window, out, 'tool-output-held')
    window.click(toggle)
    window.wait(lambda f: said(f, field)['part'] == 'Last 12 lines', 'the output did not fold back')
    time.sleep(.3)
    frame = window.read()
    after = rect_of(frame, toggle)
    # Little is left below a folded value here, so the chat may stop at its end first.
    ended = 'transcript-message/8' in frame['anchors'] and rect_of(frame, 'transcript-message/8')[3] <= bottom + 1
    require(abs(after[1] - held[1]) <= 2 or (ended and held[1] < after[1] < bottom - 200),
            f'folding lost the place: {held} / {after}')
    capture(window, out, 'tool-output-folded-back')
    # Away and back: the row is as it was left.
    reach(window, 'transcript-message/8')
    reach(window, 'tool-line/2')
    require('transcript-tool-body/build' in window.read()['anchors'], 'scrolling away closed the details')
    hide_call(window, 2, 'build')


def tool_calls_journey(window, out):
    from shell_acceptance import reset_journey_chat, reveal_row, set_appearance
    from transcript_fixture import TOOL_CALLS
    reset_journey_chat(window)
    reveal_row(window, 'stored:' + TOOL_CALLS)
    window.click('stored:' + TOOL_CALLS)
    window.wait(lambda f: f['state']['session'] == TOOL_CALLS and 'tool-line/7' in f['anchors'], 'the calls did not open')
    time.sleep(.4)
    capture(window, out, 'tool-calls-bottom')
    check_no_strip(window)

    show_call(window, 1, 'quick')
    check_fields(window, 'quick', ['in/command', 'out/output', 'in/timeout'])
    frame = window.read()
    require(said(frame, 'in/command')['value'] == 'git status --short\ngit log -1 --oneline', 'the command is not as typed')
    require(said(frame, 'out/output')['value'].splitlines()[1:] == ['?? notes.md', '1a2b3c4 Check the release'],
            'the output is not terminal text')
    for look, appearance, glass in [('dark', 'Dark', False), ('glass', 'Walglass', True), ('light', 'Light', False)]:
        set_appearance(window, appearance, glass)
        capture(window, out, 'tool-quick-' + look)
    window.click('tool-copy/in/command')
    time.sleep(.2)
    window.png(out / 'tool-copied.png')
    check_copied(lambda text: text == 'git status --short\ngit log -1 --oneline', 'one value was not copied by itself')
    set_appearance(window, 'Dark', False)
    hide_call(window, 1, 'quick')

    long_output_journey(window, out)
    for message, name, expected in [
            (3, 'patch', ['in/path', 'out/diff', 'out/files_modified', 'in/mode']),
            (4, 'web', ['in/query']),
            (5, 'agents', ['in/goal', 'out/results', 'out/total_duration_seconds', 'in/context']),
            (6, 'plain', None),
            (7, 'matches', ['in/pattern', 'in/path', 'out/matches', 'out/total_count'])]:
        show_call(window, message, name)
        if expected:
            check_fields(window, name, expected)
        reach(window, f'tool-line/{message}')
        for look, appearance in [('dark', 'Dark'), ('light', 'Light')]:
            set_appearance(window, appearance, False)
            capture(window, out, f'tool-{name}-{look}')
        set_appearance(window, 'Dark', False)
        if name == 'web':
            require(said(window.read(), 'out/data/web/0/title')['value'].endswith('part 1'), 'web results are not a list')
            require('tool-name/out/data/web/8' not in window.read()['anchors']
                    and 'tool-value/out/data/web/8' not in window.read()['anchors'], 'a long list is not folded')
        hide_call(window, message, name)


def transcript_details_journey(window, out):
    from shell_acceptance import set_appearance, reset_journey_chat
    set_appearance(window, 'Dark', False)
    tool_calls_journey(window, out)
    steps_journey(window, out)
    shown = {
        'terminal': ['in/command', 'out/output'],
        'file': ['in/path', 'out/diff', 'out/content', 'in/limit', 'in/offset'],
        'search': ['in/query', 'in/path', 'out/matches', 'out/total'],
        'generic': None,
        'failed': ['in/command', 'out/error', 'out/exit_code', 'out/stderr'],
        'running': ['in/command', 'out/output'],
    }
    for kind in ('terminal', 'file', 'search', 'generic', 'failed', 'running'):
        select(window, 'transcript-' + kind)
        capture(window, out, 'transcript-tool-' + kind + '-collapsed')
        open_tool(window, 1, kind)
        time.sleep(.3)
        if shown[kind]:
            require(sorted(fields(window.read())) == sorted(shown[kind]), f'{kind} shows {fields(window.read())}')
            check_fields(window, kind, fields(window.read()))
        capture(window, out, 'transcript-tool-' + kind)
        if kind == 'terminal':
            reach(window, 'transcript-tool-raw/terminal')
            window.click('transcript-tool-raw/terminal')
            window.wait(lambda f: 'tool-name/in/command' not in f['anchors'], 'Raw did not replace the fields')
            time.sleep(.3)
            capture(window, out, 'transcript-tool-raw')
            reach(window, 'transcript-tool-copy/terminal')
            window.click('transcript-tool-copy/terminal')
            check_copied(lambda text: 'synthetic-crate-69' in text and '"arguments"' in text,
                         'Copy did not retain the complete tool payload')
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
    narrow_tiles_journey(window, out)


def narrow_tiles_journey(window, out):
    """Three columns, two of them with a call open: the values keep to their tile."""
    from shell_acceptance import reset_journey_chat, reveal_row
    from transcript_fixture import TOOL_CALLS
    select(window, 'transcript-failed')
    open_tool(window, 1, 'failed')
    for tabs, sid in ((2, 'transcript-file'), (3, TOOL_CALLS)):
        reveal_row(window, 'stored:' + sid)
        window.click('stored:' + sid)
        window.wait(lambda f, sid=sid, tabs=tabs: f['state']['session'] == sid and f['state']['tabs'] == tabs
                    and not f['state']['refreshing'], f'{sid} did not open in its own tile')
    window.click('layout-columns')
    window.click('hide-sidebar')
    window.wait(lambda f: 'show-sidebar' in f['anchors'], 'sidebar did not close for three narrow columns')
    time.sleep(.5)
    window.click('tool-line/2')  # only this chat has a second call
    frame = window.wait(lambda f: 'transcript-tool-body/build' in f['anchors'], 'a narrow tile did not unfold a call')
    time.sleep(.35)
    frame = window.read()
    body = rect_of(frame, 'transcript-tool-body/build')
    require(body[2] - body[0] < 420, f'the tile is not narrow: {body}')
    closes = [apply_rect(v) for k, v in frame['anchors'].items() if k.startswith('tile-close-')]
    require(len(closes) == 3 and max(r[1] for r in closes) - min(r[1] for r in closes) <= 1,
            'narrow specimen did not produce three side-by-side columns')
    capture(window, out, 'transcript-narrow')
    window.click('show-sidebar')
    window.wait(lambda f: 'sidebar' in f['anchors'], 'sidebar did not reopen after narrow capture')
    reset_journey_chat(window)

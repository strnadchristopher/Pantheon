"""Editor lane: synthetic drafts only, on the private acceptance display."""
import json
import subprocess
import time
import sys
from itertools import pairwise

from parity_driver import apply_rect, require


def paste(window, text):
    process = subprocess.Popen([sys.executable, __file__, '--clipboard'], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    assert process.stdin is not None and process.stdout is not None
    process.stdin.write(text.encode())
    process.stdin.close()
    require(process.stdout.readline() == b'ready\n', 'fixture clipboard did not become ready')
    window.ids.key('v', 'Control_L')
    try:
        window.wait(lambda f: text in f['state']['draft'], 'clipboard paste did not reach editor')
    finally:
        process.terminate()
        process.wait(timeout=3)



def draft(window, text):
    window.click('draft')
    window.ids.key('a', 'Control_L')
    paste(window, text)
    window.state(draft=text)
    time.sleep(0.3)


def editor_baseline(window, out, widths=(False,)):
    """Same real-input wheel regression on the unmodified release base."""
    results = []
    for narrow in widths:
        if narrow:
            window.ids.key('Return', 'Control_L', 'Alt_L')
            window.ids.key('Return', 'Control_L', 'Alt_L')
            window.state(tabs=3)
            window.click('layout-columns')
            if window.read()['state']['flipped']:
                window.click('flip')
            window.state(layout='columns', flipped=False)
            window.click('draft')
            window.ids.key('b', 'Control_L')
            window.wait(lambda f: 'show-sidebar' in f['anchors'], 'base sidebar did not hide')
            window.resize('narrow')
        for count in (1, 12, 40, 400):
            text = '\n'.join(f'Line {n + 1}: A long draft at the editor wrapping boundary.' for n in range(count))
            draft(window, text)
            window.ids.type_ascii(' end')
            time.sleep(0.3)
            anchor = window.read()['anchors']['draft']
            frames = [{'bounds': anchor['rect'], 'lines': anchor['text']['lineRects']}]
            for _ in range(8):
                previous = window.observe.stat().st_mtime_ns
                window.ids.key('End')  # Already at the end: notify without changing source/caret.
                window.wait(lambda f: window.observe.stat().st_mtime_ns > previous, 'base did not paint a fresh frame')
                anchor = window.read()['anchors']['draft']
                frames.append({'bounds': anchor['rect'], 'lines': anchor['text']['lineRects']})
            results.append({'lines': count, 'narrow': narrow, 'frames': frames})
            (out / 'editor-baseline.json').write_text(json.dumps(results))
        window.png(out / ('editor-baseline-narrow.png' if narrow else 'editor-baseline-long.png'))
    (out / 'editor-baseline.json').write_text(json.dumps(results))
    before = window.read()['anchors']['draft']['text']['lineRects'][0][1]
    scroll_editor(window, True)
    time.sleep(0.2)
    after = window.read()['anchors']['draft']['text']['lineRects'][0][1]
    window.png(out / 'editor-baseline-wheel.png')
    require(after > before, 'BASE REGRESSION: wheel did not scroll editor')


def editor_state(window):
    return window.read()['anchors']['editor-state/draft']['text']


def scroll_editor(window, up, clicks=4):
    left, top, right, bottom = apply_rect(window.read()['anchors']['draft'])
    window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
    for _ in range(clicks):
        button = 4 if up else 5
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, True, 0)
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, False, 0)
        window.ids.lib.XFlush(window.ids.display)
        time.sleep(0.035)


def stable_frames(window, count):
    initial = window.read()
    frames = [(initial['anchors']['draft']['rect'], initial['anchors']['editor-state/draft']['text']['scroll'])]
    for _ in range(8):
        previous = editor_state(window)['frame']
        window.ids.key('c', 'Control_L')
        frame = window.wait(lambda f: f['anchors']['editor-state/draft']['text']['frame'] > previous,
                            'copy did not produce a fresh non-mutating editor frame')
        state = frame['anchors']['editor-state/draft']['text']
        require(state['shapedLines'] == 0, 'idle frame restyled unchanged text')
        frames.append((frame['anchors']['draft']['rect'], state['scroll']))
    require(all(frame == frames[0] for frame in frames), f'{count}-line editor oscillated: {frames}')
    return frames


VERTICAL_CASES = {
    # name: (draft, Down presses from the start of the last logical line)
    'plain': ('First line\nSecond line\nThird line', 1),
    'bullets': ('- one\n- two\n- three', 1),
    'wrapped': ('Intro\n' + 'A long line that keeps going ' * 14 + 'to the end', None),
    'nested': ('- top\n  - nested\n    - deeper', 1),
    'fence': ('```\nlet a = 1;\nlet b = 2;\n```', 1),
}


def caret(window):
    return editor_state(window)['caret']


def press_until(window, key, wanted, presses):
    """Press `key` up to `presses` times; return the carets seen."""
    seen = [caret(window)]
    for _ in range(presses):
        if seen[-1] == wanted:
            break
        frame = editor_state(window)['frame']
        window.ids.key(key)
        window.wait(lambda f: f['anchors']['editor-state/draft']['text']['frame'] > frame, f'{key} did not repaint')
        seen.append(caret(window))
    return seen


def editor_vertical(window, out):
    """Up and Down at the text's edges, as in every editor: Down on the last
    visual row ends the text, Up on the first starts it. The reported bug:
    Down on the last line of a bulleted list went to that line's start."""
    results = {}
    for name, (text, presses) in VERTICAL_CASES.items():
        draft(window, text)
        window.ids.key('End', 'Control_L')
        window.ids.key('Home')
        window.wait(lambda f: 0 < f['anchors']['editor-state/draft']['text']['caret'] < len(text),
                    f'{name}: Home did not leave the caret on the last line')
        last = press_until(window, 'Down', len(text), 30)
        require(last[-1] == len(text), f'{name}: Down from the last line stopped at {last}')
        require(presses is None or len(last) == presses + 1, f'{name}: Down took {len(last) - 1} presses: {last}')
        require(presses is not None or len(last) > 2, f'{name}: the long line did not wrap: {last}')
        window.ids.key('Home', 'Control_L')
        window.ids.key('End')
        window.wait(lambda f: f['anchors']['editor-state/draft']['text']['caret'] > 0,
                    f'{name}: End did not move along the first line')
        window.ids.key('Up')
        window.wait(lambda f: f['anchors']['editor-state/draft']['text']['caret'] == 0,
                    f'{name}: Up on the first line did not reach the start')
        # Walking the whole draft only moves one way and ends at the edge.
        down = press_until(window, 'Down', len(text), 40)
        require(down[-1] == len(text) and down == sorted(down), f'{name}: Down walk {down}')
        up = press_until(window, 'Up', 0, 40)
        require(up[-1] == 0 and up == sorted(up, reverse=True), f'{name}: Up walk {up}')
        results[name] = {'lastLine': last, 'down': down, 'up': up}
        if name == 'bullets':
            window.png(out / 'r5-editor-down-bullets.png')
    (out / 'r5-editor-vertical.json').write_text(json.dumps(results, indent=2))


def editor_journey(window, out):
    from shell_acceptance import rightbar_theme, reset_journey_chat
    measurements = []
    window.resize('wide')
    draft(window, '')
    window.ids.key('k', 'Control_L')
    window.state(overlay='palette', draft='')
    window.ids.key('Escape')
    window.ready()
    draft(window, 'linked word')
    window.ids.key('a', 'Control_L')
    window.ids.key('k', 'Control_L')
    window.state(draft='[linked word](https://)', overlay=None)
    window.ids.key('z', 'Control_L')
    window.state(draft='linked word')
    window.ids.key('p', 'Control_L')
    window.state(overlay='palette', draft='linked word')
    window.ids.key('Escape')
    window.ready()
    for count in (1, 12, 40, 400):
        text = '\n'.join(f'Line {n + 1}: A long draft at the editor wrapping boundary.' for n in range(count))
        draft(window, text)
        window.ids.type_ascii(' end')
        window.state(draft=text + ' end')
        time.sleep(0.25)
        measurements.append({'lines': count, 'idle': stable_frames(window, count)})
    before = editor_state(window)['scroll']
    scroll_editor(window, True)
    window.wait(lambda f: f['anchors']['editor-state/draft']['text']['scroll'] < before, 'wheel did not scroll editor')
    stable_frames(window, 400)
    window.ids.key('Home', 'Control_L')
    window.wait(lambda f: f['anchors']['editor-state/draft']['text']['scroll'] == 0, 'Ctrl Home did not reveal start')
    window.ids.key('Next')
    window.wait(lambda f: f['anchors']['editor-state/draft']['text']['caret'] > 0, 'PageDown did not navigate')
    window.ids.key('End', 'Control_L')
    window.wait(lambda f: f['anchors']['editor-state/draft']['text']['caret'] == len(f['state']['draft']), 'Ctrl End did not reveal end')
    text = 'alpha beta'
    draft(window, text)
    window.ids.key('a', 'Control_L')
    window.ids.key('b', 'Control_L')
    window.state(draft='**alpha beta**')
    window.ids.key('z', 'Control_L')
    window.state(draft=text)
    window.ids.key('z', 'Control_L', 'Shift_L')
    window.state(draft='**alpha beta**')
    draft(window, 'label')
    window.ids.key('a', 'Control_L')
    paste(window, 'https://example.com')
    window.state(draft='[label](https://example.com)')
    window.ids.type_ascii(' next')
    window.state(draft='[label](https://example.com) next')
    draft(window, '- [x] done')
    window.ids.key('Return')
    window.state(draft='- [x] done\n- [ ] ')
    window.ids.key('Return')
    window.state(draft='- [x] done\n')
    draft(window, '```rust')
    window.ids.key('Return')
    window.state(draft='```rust\n\n```')
    window.ids.type_ascii('let value')
    window.ids.key('Return')
    window.state(draft='```rust\nlet value\n\n```')
    # One contiguous 20k line catches full-buffer reshaping and tokenization costs.
    large = 'quiet **markdown** draft ' * 800
    draft(window, large)
    window.ids.key('End', 'Control_L')
    started = time.monotonic()
    window.ids.type_ascii('x')
    window.state(draft=large + 'x')
    measurements.append({'characters': len(large), 'editToObservedMs': (time.monotonic() - started) * 1000, 'layout': editor_state(window)})
    (out / 'editor-measurements.json').write_text(json.dumps(measurements, indent=2))
    require(editor_state(window)['shapeMicros'] < 16000, '20k draft shaping exceeded 16ms')
    incremental_height = editor_state(window)['contentHeight']
    draft(window, large + 'x')
    require(editor_state(window)['contentHeight'] == incremental_height, 'incremental wrapping differs from fresh layout')
    sample = ('# The quiet archive\n'
              '**Bold** *italic* ~~struck~~ `code` [link](https://example.com) ==light==\n'
              '> Keep the original words.\n'
              '- A small list\n'
              '1. A numbered thought\n'
              '- [ ] Check the lantern\n'
              '---\n'
              '```rust\n'
              'let light = "steady";\n'
              '```\n'
              '| Room | State |\n'
              '| --- | --- |\n'
              '| Archive | Ready |')
    for glass in (True, False):
        rightbar_theme(window, out, glass)
        suffix = '-glass' if glass else '-dark'
        draft(window, sample)
        # Blur leaves every markdown span in preview; scroll back to the top.
        window.ids.key('Home', 'Control_L')
        window.ids.key('Escape')
        time.sleep(0.25)
        window.png(out / ('editor-live-preview' + suffix + '.png'))
        if glass:
            window.png(out / 'editor-live-preview.png')
        frame = window.read()
        checkbox_line = frame['anchors']['draft']['text']['lineRects'][5]
        left, _, _, _ = apply_rect(frame['anchors']['draft'])
        window.ids.move_in_client(window.window, round(left + 8), round((checkbox_line[1] + checkbox_line[3]) / 128))
        window.ids.button(True)
        window.ids.button(False)
        window.state(draft=sample.replace('- [ ]', '- [x]'))
        window.png(out / ('editor-task-checked' + suffix + '.png'))
        window.ids.button(True)
        window.ids.button(False)
        window.state(draft=sample)
        window.click('draft')
        window.ids.key('Home', 'Control_L')
        window.ids.key('Down')
        window.ids.key('Home')
        window.ids.key('Right')
        time.sleep(0.2)
        window.png(out / ('editor-caret-in-span' + suffix + '.png'))
        if glass:
            window.png(out / 'editor-caret-in-span.png')
        draft(window, '\n'.join(f'Note {n + 1}: keep **raw markdown** and `code` intact.' for n in range(400)))
        window.ids.key('Home', 'Control_L')
        scroll_editor(window, False, 12)
        stable_frames(window, 400)
        window.png(out / ('editor-long-scrolled' + suffix + '.png'))
        if glass:
            window.png(out / 'editor-long-scrolled.png')
        window.ids.key('Return', 'Control_L', 'Alt_L')
        window.ids.key('Return', 'Control_L', 'Alt_L')
        window.state(tabs=3)
        window.click('layout-columns')
        if window.read()['state']['flipped']:
            window.click('flip')
        window.state(layout='columns', flipped=False)
        window.click('draft')
        window.ids.key('b', 'Control_L')
        window.wait(lambda f: 'show-sidebar' in f['anchors'], 'sidebar did not hide for three columns')
        window.resize('narrow')
        window.wait(lambda f: apply_rect(f['anchors']['draft'])[2] - apply_rect(f['anchors']['draft'])[0] < 340,
                    'three side-by-side columns did not become narrow')
        anchors = window.read()['anchors']
        controls = [apply_rect(anchors[name]) for name in ('composer-attach', 'model-pill', 'composer-effort-pill', 'send')]
        require(max(box[1] for box in controls) - min(box[1] for box in controls) <= 1,
                'the narrow composer toolbar wrapped')
        require(all(a[2] <= b[0] for a, b in pairwise(controls)),
                'the narrow composer toolbar controls overlap')
        for count in (1, 12, 40, 400):
            draft(window, '\n'.join(f'Narrow line {n + 1}: preserve the wrapping boundary.' for n in range(count)))
            window.ids.type_ascii(' end')
            time.sleep(0.25)
            measurements.append({'narrowLines': count, 'theme': suffix, 'idle': stable_frames(window, count)})
        draft(window, sample)
        window.ids.key('Home', 'Control_L')
        time.sleep(0.25)
        measurements.append({'narrow': suffix, 'idle': stable_frames(window, 40)})
        window.png(out / ('editor-narrow' + suffix + '.png'))
        if glass:
            window.png(out / 'editor-narrow.png')
        if not glass:
            window.ids.key('End', 'Control_L')
            window.ids.key('Return')
            window.wait(lambda f: any(role == 'user' and text == sample for role, text in f['state']['messages']), 'live preview changed the submitted raw markdown')
        window.resize('wide')
        window.click('show-sidebar')
        window.wait(lambda f: 'sidebar' in f['anchors'], 'sidebar did not return')
        reset_journey_chat(window)
    (out / 'editor-measurements.json').write_text(json.dumps(measurements, indent=2))


def clipboard():
    # X11 selection owner on the isolated acceptance display. No live clipboard.
    from Xlib import X, display, protocol
    value = sys.stdin.buffer.read()
    connection = display.Display()
    owner = connection.screen().root.create_window(0, 0, 1, 1, 0, X.CopyFromParent)
    selection = connection.intern_atom('CLIPBOARD')
    utf8 = connection.intern_atom('UTF8_STRING')
    targets = connection.intern_atom('TARGETS')
    owner.set_selection_owner(selection, X.CurrentTime)
    connection.sync()
    print('ready', flush=True)
    while True:
        event = connection.next_event()
        if event.type != X.SelectionRequest:
            continue
        prop = event.property or event.target
        if event.target == targets:
            event.requestor.change_property(prop, connection.intern_atom('ATOM'), 32, [utf8, targets])
        else:
            event.requestor.change_property(prop, event.target, 8, value)
        event.requestor.send_event(protocol.event.SelectionNotify(time=event.time, requestor=event.requestor,
            selection=event.selection, target=event.target, property=prop))
        connection.flush()


if __name__ == '__main__' and sys.argv[1:] == ['--clipboard']:
    clipboard()

"""Transcript lane's isolated synthetic interaction checks and screenshot journey."""
import json
import os
from pathlib import Path
import time
from parity_driver import apply_rect, require


def move_to(window, anchor, dx=0, dy=0):
    frame = window.wait(lambda f: anchor in f['anchors'], f'{anchor} not painted')
    left, top, right, bottom = apply_rect(frame['anchors'][anchor])
    window.ids.move_in_client(window.window, round((left + right) / 2 + dx), round((top + bottom) / 2 + dy))
    return frame


def wheel(window, count, up=True):
    for _ in range(count):
        button = 4 if up else 5
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, True, 0)
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, False, 0)
        window.ids.lib.XFlush(window.ids.display)
        time.sleep(.03)


def open_stored(window, sid):
    """Chats made by earlier journeys can push the row under the status bar."""
    wheel(window, 100)
    for _ in range(40):
        frame = window.read()
        row = frame['anchors'].get('stored:' + sid)
        if row and apply_rect(row)[3] <= window.runner.contract['viewports']['wide'][1] - 60:
            break
        wheel(window, 1, up=False)
        time.sleep(.1)
    window.click('stored:' + sid)


def open_polish(window):
    open_stored(window, 'transcript-polish')


def scroll_under_top(window):
    left, top, right, bottom = apply_rect(window.read()['anchors']['chat'])
    window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
    for _ in range(30):
        wheel(window, 1)
        time.sleep(.07)
        frame = window.read()
        if 'transcript-bottom' in frame['anchors'] and any(apply_rect(v)[1] < top + 32 and apply_rect(v)[3] > top + 8
               for k, v in frame['anchors'].items() if k.startswith('transcript-text/')):
            return
    raise RuntimeError('no text crossed the top fade')


def code_wrap_journey(window, out):
    window.ids.move_in_client(window.window, 150, 400)
    open_polish(window)
    window.wait(lambda f: 'code' in f['anchors'], 'PowerShell block missing')
    window.runner.contract['viewports']['shell-760'] = [760, 720]
    for view in ('wide', 'shell-760'):
        window.resize(view)
        time.sleep(.4)
        frame = window.read()
        code = frame['anchors']['code']
        left, top, right, bottom = code['rect']
        rows = code['text']['lineRects']
        raw = code['text']['value']
        window.png(out / f'code-{view}.png')
        require(len(rows) > 1 and '\n' not in raw and raw.endswith("'Verified'"), 'expected soft wraps')
        # The probe stops at the last glyph's origin on wrapped rows. Include
        # its advance (0.6 em for JetBrains Mono ASCII), not just the origin.
        advance = round(code['text']['size'] * .6)
        require(all(left <= x <= end and end + (advance if i < len(rows) - 1 else 0) <= right
                    and top <= y < base <= bottom for i, (x, y, end, base) in enumerate(rows)),
                f'{view}: code rows escape content bounds: {rows} vs {code["rect"]}')
    window.click('code-copy/25-2048')
    window.wait(lambda f: 'code-copied' in f['anchors'], 'copy not acknowledged')
    window.click('draft')
    window.ids.key('v', 'Control_L')
    window.wait(lambda f: f['state']['draft'] == raw, 'soft wraps changed clipboard text')


def transcript_journey(window, out):
    window.ids.move_in_client(window.window, 150, 400)
    open_polish(window)
    window.wait(lambda f: len(f['state']['messages']) == 27, 'transcript fixture did not load')
    time.sleep(.3)
    frame = window.read()
    window.wait(lambda f: len(f['anchors'].get('code', {}).get('text', {}).get('syntaxColors', [])) >= 3, 'installed syntax colors missing')
    (out / 'transcript-initial.json').write_text(json.dumps(frame))
    window.png(out / 'transcript-initial.png')
    move_to(window, 'transcript-message/25')
    time.sleep(.15)
    window.png(out / 'transcript-assistant-actions.png')
    move_to(window, 'transcript-message/24')
    time.sleep(.15)
    window.png(out / 'transcript-user-actions.png')
    window.click('code-copy/25-2048')
    window.wait(lambda f: 'code-copied' in f['anchors'], 'copy checkmark missing')
    time.sleep(.12)
    window.png(out / 'transcript-code-copied.png')
    time.sleep(1.55)
    window.wait(lambda f: 'code-copied' not in f['anchors'], 'copy checkmark did not reset')
    window.png(out / 'transcript-code-copy.png')

    window.click('code-view/25-2048')
    window.wait(lambda f: 'file-viewer-text' in f['anchors'], 'the code block did not open in the viewer')
    window.png(out / 'integration-transcript-code-viewer.png')
    window.click('file-viewer-close')
    window.wait(lambda f: 'file-viewer' not in f['anchors'], 'the viewer did not close')
    window.click('transcript-text/25-0', from_edge=(20, 8))
    window.wait(lambda f: 'file-viewer' in f['anchors'], 'local file link did not open the viewer')
    window.png(out / 'integration-transcript-file-link.png')
    window.click('file-viewer-close')
    window.wait(lambda f: 'file-viewer' not in f['anchors'], 'the viewer did not close')

    frame = window.read()
    p = apply_rect(frame['anchors']['transcript-text/25-1024'])
    window.ids.move_in_client(window.window, round(p[0] + 30), round(p[1] + 8))
    for _ in range(2):
        window.ids.button(True)
        window.ids.button(False)
        time.sleep(.07)
    word = window.read()['state']['transcriptSelection']
    require(word['end'][1] > word['anchor'][1], 'double click did not select a word')
    window.ids.button(True)
    window.ids.button(False)
    window.wait(lambda f: f['state']['transcriptSelection']['anchor'][1] == 0 and f['state']['transcriptSelection']['end'][1] > word['end'][1], 'triple click did not select a paragraph')['state']['transcriptSelection']
    time.sleep(.4)

    # Drag from prose into the code block, retaining the pointer-down screenshot.
    frame = window.read()
    p = apply_rect(frame['anchors']['transcript-text/25-1024'])
    c = apply_rect(frame['anchors']['transcript-text/25-2048'])
    window.ids.move_in_client(window.window, round(p[0] + 15), round(p[1] + 8))
    window.ids.button(True)
    for n in range(1, 13):
        window.ids.move_in_client(window.window, round(p[0] + 15 + (c[0] + 170 - p[0] - 15) * n / 12),
                                  round(p[1] + 8 + (c[1] + 40 - p[1] - 8) * n / 12))
        time.sleep(.015)
    window.png(out / 'transcript-selection.png')
    window.ids.button(False)
    selected = window.read()['state']['transcriptSelection']
    require(selected['anchor'][0] != selected['end'][0], 'selection did not cross blocks')
    # Right-click Copy uses the same selection as the keyboard shortcut.
    window.ids.xtest.XTestFakeButtonEvent(window.ids.display, 3, True, 0)
    window.ids.xtest.XTestFakeButtonEvent(window.ids.display, 3, False, 0)
    window.ids.lib.XFlush(window.ids.display)
    window.wait(lambda f: 'selection-copy' in f['anchors'], 'selection context menu did not open')
    window.png(out / 'transcript-selection-menu.png')
    window.click('selection-copy')
    window.ids.key('c', 'Control_L')
    window.click('draft')
    window.ids.key('v', 'Control_L')
    frame = window.wait(lambda f: 'release_ready' in f['state']['draft'], 'Ctrl+C did not copy selection')
    window.ids.key('a', 'Control_L')
    window.ids.key('BackSpace')

    scroll_under_top(window)
    window.wait(lambda f: 'transcript-bottom' in f['anchors'], 'scroll-to-bottom did not appear')
    window.png(out / 'transcript-top-fade.png')
    window.click('transcript-bottom')
    window.wait(lambda f: 'transcript-bottom' not in f['anchors'], 'follow did not resume')
    window.wait(lambda f: 'transcript-background-result' in f['anchors'], 'background result missing')
    window.png(out / 'transcript-background-result.png')

    # A synthetic palette in the disposable home lets the real Archie Glass
    # setting exercise transparent surfaces without reading the user's wallpaper.
    home = Path(os.environ['HOME'])
    require(home.is_relative_to(out), 'theme fixture escaped disposable home')
    palette = home / '.local/share/wal-glass/palette.json'
    palette.parent.mkdir(parents=True, exist_ok=True)
    palette.write_text(json.dumps({'background': '#161b22', 'surface': '#202730',
        'foreground': '#eef2f6', 'accent': '#9cc7ec', 'selection_text': '#111820',
        'selection_contrast': 10, 'worst_case_body_contrast': 10}))
    from shell_acceptance import set_appearance
    for theme, appearance, glass in (("light", "Light", False), ("archie", "Walglass", True), ("dark", "Dark", False)):
        set_appearance(window, appearance, glass)
        window.png(out / f'transcript-theme-{theme}.png')
        if glass:
            scroll_under_top(window)
            window.png(out / 'transcript-glass-top-fade.png')
            window.click('transcript-bottom')
            window.wait(lambda f: 'transcript-bottom' not in f['anchors'], 'glass follow did not resume')

    window.click('message-edit/24')
    window.wait(lambda f: f['state']['draft'].startswith('Show the release check'), 'Edit did not restore composer text')
    window.png(out / 'transcript-edit.png')
    # Sending the edited draft performs the fenced rewind.
    window.click('draft')
    window.ids.key('a', 'Control_L')
    window.ids.type_ascii('Show the edited release check.')
    window.ids.key('Return')
    window.wait(lambda f: not f['state']['running'] and not f['state']['refreshing'] and len(f['state']['messages']) == 26 and f['state']['messages'][-1][0] == 'assistant' and any('edited release' in t for _, t in f['state']['messages']), 'edit rewind did not complete')
    require(len(window.read()['state']['messages']) == 26, 'edit appended instead of rewinding')
    window.click('draft')
    window.ids.type_ascii('Keep this unsent draft.')
    move_to(window, 'transcript-message/25')
    generation = window.read()['state']['generation']
    window.click('message-retry/25')
    window.wait(lambda f: f['state']['generation'] > generation and not f['state']['refreshing'], 'retry generation did not advance')
    window.wait(lambda f: not f['state']['running'] and len(f['state']['messages']) == 26, 'retry did not settle')
    time.sleep(.3)
    require(window.read()['state']['draft'] == 'Keep this unsent draft.', 'retry overwrote the unsent draft')
    window.click('draft')
    window.ids.key('a', 'Control_L')
    window.ids.key('BackSpace')
    move_to(window, 'transcript-message/24')
    window.click('message-fork/24')
    window.wait(lambda f: f['state']['session'] != 'transcript-polish' and len(f['state']['messages']) == 25, 'fork did not create a child through the selected row')
    window.png(out / 'transcript-fork.png')

    # Close the child tile after verifying its durable history, then stream in the parent.
    window.ids.key('w', 'Control_L')
    window.wait(lambda f: f['state']['tabs'] == 2, 'fork tile did not close')
    window.click('stored:transcript-polish')
    window.wait(lambda f: f['state']['session'] == 'transcript-polish' and not f['state']['refreshing'], 'parent did not become active')
    # Pause the synthetic transport at a known live prefix while the pointer
    # detaches. New deltas then continue before the real settlement assertion.
    hold = window.private.parent / 'transcript-settlement.hold'
    hold.touch()
    content = {'prompt': 'fixture transcript stream'}
    window.runner.content = content
    window.submit()
    window.wait(lambda f: f['state']['running'], 'stream did not start')
    time.sleep(.7)
    left, top, right, bottom = apply_rect(window.read()['anchors']['chat'])
    window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
    wheel(window, 2)
    time.sleep(.1)
    frame = window.read()
    (out / 'transcript-stream-debug.json').write_text(json.dumps(frame))
    prefix = f"transcript-text/{len(frame['state']['messages'])}-"
    candidates = [(k, apply_rect(v)) for k, v in frame['anchors'].items()
                  if k.startswith(prefix) and apply_rect(v)[1] < 600 and apply_rect(v)[3] > 100]
    require(candidates, 'stream had no visible selectable text')
    _key, rect = candidates[-1]
    text_y = round(max(70, rect[1]) + 8)
    window.ids.move_in_client(window.window, round(rect[0] + 20), text_y)
    for _ in range(2):
        window.ids.button(True)
        window.ids.button(False)
        time.sleep(.07)
    selected_frame = window.wait(lambda f: f['state']['transcriptSelection']['anchor'] is not None
        and f['state']['transcriptSelection']['anchor'][0][0] == len(f['state']['messages'])
        and f['state']['transcriptSelection']['end'][1] > f['state']['transcriptSelection']['anchor'][1], 'stream text was not selected')
    selection = selected_frame['state']['transcriptSelection']
    time.sleep(.3)
    require(window.read()['state']['transcriptSelection'] == selection, 'stream append reset selection')
    window.png(out / 'transcript-stream-selection.png')
    # Once the transport pauses, measured rows and the follow control stop
    # changing underneath the pointer. Selection checks above still run live.
    window.wait(lambda f: len(f['state']['stream']) >= 12000 and f['state']['running'] and hold.with_suffix('.paused').exists(), 'live reply did not pause for stream-anchor check')
    if 'transcript-bottom' in window.read()['anchors']:
        window.click('transcript-bottom')
        window.wait(lambda f: 'transcript-bottom' not in f['anchors'], 'follow did not resume before stream-anchor check')
    time.sleep(.3)
    left, top, right, bottom = apply_rect(window.read()['anchors']['chat'])
    window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
    wheel(window, 4)
    try:
        window.wait(lambda f: 'transcript-bottom' in f['anchors'] and f['state']['running']
                    and f['state']['transcriptScrollItem'] == 'stream', 'reader did not detach inside the streaming reply')
        time.sleep(.15)
        detached_offset = window.read()['state']['transcriptScrollOffset']
        require(detached_offset > 0, 'stream invalidation reset the detached offset')
        window.png(out / 'transcript-stream-bottom.png')
    finally:
        (out / 'transcript-detach-debug.json').write_text(json.dumps(window.read()))
        hold.unlink(missing_ok=True)
    settled = window.wait(lambda f: not f['state']['running'] and not f['state']['refreshing'] and not f['state']['stream'] and 'transcript-bottom' in f['anchors'] and f['state']['transcriptScrollItem'] == 'message', 'settlement reset the scroll position')
    require(abs(settled['state']['transcriptScrollOffset'] - detached_offset) <= 1, 'settlement changed the detached offset')
    window.png(out / 'transcript-after-stream-scrolled.png')
    window.click('transcript-bottom')
    window.wait(lambda f: 'transcript-bottom' not in f['anchors'], 'smooth bottom scroll did not finish')
    (out / 'transcript-final.json').write_text(json.dumps(window.read()))

"""Smooth-caret lane: the composer caret glides between positions, then idles.

Run with `archie.sh accept PARITY_SMOOTH_CARET_ONLY=1`. The variable also tells
the app to paint the caret under observation (it normally hides it for stable
captures). Checks, on the real composer with XTest keys:
- a live (unheld) move paints frames strictly between the old and new caret,
  then settles exactly on the logical caret (`caretXY`);
- frozen mid-glide captures (`.caret-animation-hold`) for Home and for Up across
  a line change, plus a cropped, enlarged frame sequence and GIF;
- a settled caret requests no frames: the editor's paint counter stays put.
"""
import json
import subprocess
import time

from parity_driver import require

UNIT = 64  # probe units per logical pixel
STATE = 'editor-state/draft'


def state(frame):
    return frame['anchors'][STATE]['text']


def editor(window):
    return state(window.read())


def settled(s):
    return s['caretPainted'] == s['caretXY'] and not s['caretGliding']


def wait_settled(window, reason, after=-1):
    """A settled frame painted after paint number `after` (a key's own repaint)."""
    return state(window.wait(lambda f: STATE in f['anchors'] and state(f)['frame'] > after
                             and settled(state(f)), reason))


def idle_paints(window, seconds=1.0):
    """Editor paints while nothing happens: must be zero once settled."""
    before = editor(window)['frame']
    time.sleep(seconds)
    return editor(window)['frame'] - before


def crop(window, out, name, rects, pad=(28, 14)):
    """Screenshot, then crop around `rects` (probe units) and enlarge 8x."""
    full = out / f'smooth-caret-{name}.png'
    window.png(full)
    scale = editor(window)['scale']
    left = min(r[0] for r in rects) / UNIT - pad[0]
    top = min(r[1] for r in rects) / UNIT - pad[1]
    right = max(r[2] for r in rects) / UNIT + pad[0]
    bottom = max(r[3] for r in rects) / UNIT + pad[1]
    box = [round(v * scale) for v in (left, top, right - left, bottom - top)]
    zoom = out / f'smooth-caret-{name}-zoom.png'
    subprocess.run(['magick', str(full), '-crop', f'{box[2]}x{box[3]}+{box[0]}+{box[1]}', '+repage',
                    '-filter', 'point', '-resize', '800%', str(zoom)], check=True, timeout=20)
    return zoom


def held_move(window, hold, ms, key, start_key, reason):
    """Settle at `start_key`, freeze glides at `ms`, press `key`; return (from, to, painted)."""
    hold.unlink(missing_ok=True)
    before = editor(window)['frame']
    window.ids.key(*start_key)
    origin = wait_settled(window, f'{reason}: start did not settle', before)
    hold.write_text(str(ms))
    window.ids.key(key)
    frame = window.wait(lambda f: state(f)['caret'] != origin['caret']
                        and state(f)['caretXY'] != origin['caretXY'], f'{reason}: {key} did not move the caret')
    time.sleep(0.15)  # past an unheld glide: anything still between is the hold
    s = editor(window)
    return origin['caretXY'], s['caretXY'], s['caretPainted']


def between(a, b, v):
    return min(a, b) < v < max(a, b)


def journey(window, out):
    from shell_acceptance import reset_journey_chat
    hold = window.observe.with_suffix('.caret-animation-hold')
    hold.unlink(missing_ok=True)
    report = {}
    reset_journey_chat(window)
    window.resize('wide')
    window.click('draft')
    window.ids.key('a', 'Control_L')
    window.ids.key('BackSpace')
    window.state(draft='')
    first = wait_settled(window, 'focused empty composer did not settle')
    require(first['caretPainted'] == first['caretXY'], 'first focus glided instead of landing')
    report['idleBeforeWindows'] = [idle_paints(window) for _ in range(3)]
    report['idleBefore'] = report['idleBeforeWindows'][-1]

    text = 'The quick brown fox jumps'
    window.ids.type_ascii(text)
    window.state(draft=text)
    typed = wait_settled(window, 'typing did not settle')

    # Live glide: Home from the end, sampled as fast as the probe publishes.
    window.ids.key('Home')
    samples, deadline = [], time.monotonic() + 0.6
    while time.monotonic() < deadline:
        frame = window.read()
        if frame and STATE in frame['anchors']:
            s = state(frame)
            if not samples or s['frame'] != samples[-1]['frame']:
                samples.append(s)
        time.sleep(0.002)
    home = wait_settled(window, 'Home did not settle')
    start_x, end_x = typed['caretXY'][0], home['caretXY'][0]
    require(end_x < start_x, 'Home did not move the logical caret left')
    gliding = [s for s in samples if s['caretXY'] == home['caretXY'] and between(start_x, end_x, s['caretPainted'][0])]
    require(gliding, f'no live frame painted the caret mid-glide: {[(s["caretXY"][0], s["caretPainted"][0]) for s in samples]}')
    require(home['caretPainted'] == home['caretXY'], 'settled caret is not on the logical caret')
    report['live'] = [{'frame': s['frame'], 'target': s['caretXY'][0] / UNIT, 'painted': s['caretPainted'][0] / UNIT,
                       'gliding': s['caretGliding']} for s in samples]

    # Frozen sequence for Home: cropped, enlarged frames and a GIF.
    sequence = []
    rects = [typed['caretXY'], home['caretXY']]
    for ms in (0, 10, 20, 35, 55, 80, 100):
        old, new, painted = held_move(window, hold, ms, 'Home', ('End',), f'Home hold {ms}ms')
        if 0 < ms < 100:
            require(between(old[0], new[0], painted[0]), f'held {ms}ms caret is not between old and new: {old} {new} {painted}')
        sequence.append({'ms': ms, 'painted': painted[0] / UNIT})
        crop(window, out, f'home-{ms:03d}ms', rects)
    require([s['painted'] for s in sequence] == sorted([s['painted'] for s in sequence], reverse=True),
            f'held sequence is not monotone: {sequence}')
    report['homeSequence'] = sequence
    hold.unlink()
    frames = [str(out / f'smooth-caret-home-{ms:03d}ms-zoom.png') for ms in (0, 10, 20, 35, 55, 80, 100)]
    subprocess.run(['magick', '-delay', '5', *frames, '-delay', '60', frames[-1], '-loop', '0',
                    str(out / 'smooth-caret-home.gif')], check=True, timeout=30)

    # Line change: Up from the second line glides vertically.
    window.ids.key('End')
    window.ids.type_ascii('\nover the lazy dog')
    window.state(draft=text + '\nover the lazy dog')
    wait_settled(window, 'second line did not settle')
    old, new, painted = held_move(window, hold, 35, 'Up', ('End', 'Control_L'), 'Up hold')
    require(new[1] < old[1], 'Up did not move to the line above')
    require(between(old[1], new[1], painted[1]), f'Up caret not between lines: {old} {new} {painted}')
    crop(window, out, 'up-035ms', [old, new])
    report['up'] = {'from': old, 'to': new, 'painted': painted}
    hold.unlink()
    up = wait_settled(window, 'Up did not settle after the hold was released')
    require(up['caretPainted'] == up['caretXY'], 'Up settled off the logical caret')
    crop(window, out, 'up-settled', [old, new])

    # Typing settles and then idles: no frames for a still caret.
    window.ids.type_ascii(' and more')
    window.wait(lambda f: ' and more' in f['state']['draft'], 'typing did not land')
    wait_settled(window, 'typing did not settle')
    time.sleep(0.2)
    report['idleAfterWindows'] = [idle_paints(window) for _ in range(3)]
    report['idleAfter'] = report['idleAfterWindows'][-1]
    require(report['idleAfter'] <= report['idleBefore'],
            f'settled caret keeps painting: {report["idleAfter"]} vs {report["idleBefore"]} idle frames')
    window.png(out / 'smooth-caret-settled.png')
    (out / 'smooth-caret.json').write_text(json.dumps(report, indent=2))
    print(f'Smooth caret: {len(gliding)} live mid-glide frames, idle paints {report["idleBefore"]} -> '
          f'{report["idleAfter"]}, sequence {[s["painted"] for s in sequence]}', flush=True)
    window.ids.key('a', 'Control_L')
    window.ids.key('BackSpace')
    window.state(draft='')

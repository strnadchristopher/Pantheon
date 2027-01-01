"""Real GPUI shared Home: assistant attention, ordinary reply, no auxiliary Home UI."""
import json
import os
import time

from transcript_fixture import (FORMER_HOME, HOME, HOME_ATTENTION, HOME_OPENING_PROMPT, HOME_OPENING_REPLY,
                                HOME_QUESTION, HOME_STOPPED_RESULT, HOME_TASK,
                                LONG_HOME_ROWS, HOME_TASK_MODEL, HOME_TASK_PROMPT, HOME_TASK_PROVIDER, HOME_TASK_RESULT)
from parity_driver import Unavailable, apply_rect, require


def check_home_history(frame):
    require(frame['state']['messages'] == [['user', HOME_QUESTION], ['assistant', HOME_ATTENTION]],
            'Home did not keep its messages on both sides of the hidden marker')
    require(frame['state']['transcriptItems'] == 2, 'Home has an extra transcript scroll item')
    require('home-thread-boundary' not in frame['anchors'], 'the historical Home marker painted')
    require(not any(key.startswith('praxis-') for key in frame['anchors']), 'the removed activity dock painted')


def reveal_in_transcript(window, name, unpainted_wheel=4):
    """Wheel the focused transcript until a control sits fully inside its viewport."""
    last = None
    for _ in range(20):
        frame = window.wait(lambda f: 'transcript-viewport' in f['anchors'], 'the transcript did not paint')
        view_left, view_top, view_right, view_bottom = apply_rect(frame['anchors']['transcript-viewport'])
        if name not in frame['anchors']:
            # Unpainted: wheel toward it (4 scrolls up to older rows, 5 down to newer ones).
            window.ids.move_in_client(window.window, round((view_left + view_right) / 2),
                                      round((view_top + view_bottom) / 2))
            window.ids.xtest.XTestFakeButtonEvent(window.ids.display, unpainted_wheel, True, 0)
            window.ids.xtest.XTestFakeButtonEvent(window.ids.display, unpainted_wheel, False, 0)
            window.ids.lib.XFlush(window.ids.display)
            time.sleep(0.2)
            continue
        left, top, right, bottom = apply_rect(frame['anchors'][name])
        # A couple of pixels of slack: a card at the very top of the scroll can sit a border's
        # width above the viewport's rounded edge.
        if top >= view_top - 2 and bottom <= view_bottom + 2:
            return
        last = (top, bottom, view_top, view_bottom)
        window.ids.move_in_client(window.window, round((left + right) / 2), round((view_top + view_bottom) / 2))
        wheel = 5 if bottom > view_bottom else 4  # X11 wheel: 5 scrolls down, 4 up
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, wheel, True, 0)
        window.ids.xtest.XTestFakeButtonEvent(window.ids.display, wheel, False, 0)
        window.ids.lib.XFlush(window.ids.display)
        time.sleep(0.2)
    raise RuntimeError(f'{name} never scrolled into the transcript (top, bottom, view top, view bottom): {last}')


def check_task_model(window, model, provider, label):
    frame = window.state(home=False, session=HOME_TASK, refreshing=False, composerModel=model, composerProvider=provider)
    require(frame['anchors']['model-pill']['ax']['name'] == label, 'the composer pill has the wrong model label')
    return frame


def follow_up_on_task(window, calls_path, text, model, provider):
    window.click('draft')
    window.ids.type_ascii(text)
    window.state(draft=text, running=False)
    window.click('send')
    window.wait(lambda f: not f['state']['running'] and ['assistant', f'Fixture reply: {text}'] in f['state']['messages'],
                'the subagent follow-up did not settle')
    calls = [json.loads(line) for line in calls_path.read_text(encoding='utf-8-sig').splitlines()]
    task_calls = [c for c in calls if c.get('session_id') == HOME_TASK]
    require(not any(c['method'] == 'session.mutate' for c in task_calls), 'sending changed the subagent route')
    submit = next(c for c in reversed(task_calls) if c['method'] == 'prompt.submit')
    require((submit['model'], submit['provider']) == (model, provider), 'the follow-up used a different route')


def message_time(window, out):
    """Resting on a message shows when it came through, beside Copy, without moving anything."""
    def timed(frame):
        return sorted(name for name in frame['anchors'] if name.startswith('message-time/'))

    frame = window.wait(lambda f: len(timed(f)) >= 2 and f, 'the new messages have no time')
    name = timed(frame)[-1]
    require(':' in frame['anchors'][name]['text']['text'], 'the time is not a clock time')
    box = apply_rect(frame['anchors'][name])
    window.ids.move_in_client(window.window, round((box[0] + box[2]) / 2), round((box[1] + box[3]) / 2))
    time.sleep(0.4)
    window.png(out / 'message-time-hover.png')
    require(apply_rect(window.read()['anchors'][name]) == box, 'the hovered row moved')


def working_row(window, out):
    """One row while Oracle works; it names the step and opens the turn's tool calls."""
    frame = window.wait(lambda f: f['anchors'].get('oracle-working', {}).get('text', {}).get('calls') == 2,
                        'Oracle has no working row for its calls')
    require('README.md' in frame['anchors']['oracle-working']['text']['label'],
            f"the row does not name the step: {frame['anchors']['oracle-working']['text']}")
    require('composer-activity-pill' not in frame['anchors'], 'a second working item paints by the composer')
    window.png(out / 'oracle-working-row.png')
    window.click('oracle-working')
    window.wait(lambda f: {'tool-line/0', 'tool-line/1'} <= set(f['anchors']), 'the popup does not list the calls')
    time.sleep(0.5)
    window.png(out / 'oracle-tool-calls.png')
    anchors = window.read()['anchors']
    view, oldest = (apply_rect(anchors[name]) for name in ('activity-scroll', 'tool-line/0'))
    require(oldest[3] <= view[3], f'two calls do not fit the popup: {oldest} in {view}')
    window.ids.key('Escape')
    window.wait(lambda f: 'composer-activity-popover' not in f['anchors'], 'Escape did not close the calls')


def open_the_task(window, log):
    """Outcomes paint no card in Home; the task opens from the list and keeps its own model."""
    anchors = window.read()['anchors']
    require(not any(key.startswith('task-notice') for key in anchors), 'an outcome card painted in Home')
    window.click(f'stored:{HOME_TASK}')
    check_task_model(window, HOME_TASK_MODEL, HOME_TASK_PROVIDER, 'Claude Opus 5.5 1M')
    calls_path = log.with_name('composer-calls.jsonl')
    follow_up_on_task(window, calls_path, 'Check the packaging logs too.', HOME_TASK_MODEL, HOME_TASK_PROVIDER)
    window.state(refreshing=False)
    before_update = len(calls_path.read_text(encoding='utf-8-sig').splitlines())
    log.with_name('home-task-model.release').touch()
    window.click('model-pill')
    window.state(overlay='model-picker')
    check_task_model(window, 'second-model', 'mock', 'Second Model')
    calls = calls_path.read_text(encoding='utf-8-sig').splitlines()[before_update:]
    require(not any(json.loads(line)['method'] == 'session.resume' for line in calls),
            'the subagent picker needed a resume to show its changed model')
    window.ids.key('Escape')
    window.state(overlay=None)
    follow_up_on_task(window, calls_path, 'Summarize the packaging logs.', 'second-model', 'mock')
    window.click('noah-home')
    window.state(home=True, session=HOME)


def long_history(window, out, log):
    """A long Oracle opens on its newest page; older pages join above without moving the reader."""
    log.with_name('home-long-history').touch()
    window.click(f'stored:{FORMER_HOME}')
    window.state(home=False)
    window.click('noah-home')
    newest = f'Row {LONG_HOME_ROWS - 1}. '
    opened = window.wait(lambda f: f['state']['home'] and f['state']['messages']
                         and f['state']['messages'][-1][1].startswith(newest), 'the long Oracle did not open')
    held = len(opened['state']['messages'])
    require(held == 100 and opened['state']['olderMessages'], f'Oracle opened on {held} messages, not its newest page')
    window.png(out / 'oracle-long-open.png')

    left, top, right, bottom = apply_rect(opened['anchors']['transcript-viewport'])

    def notch(button):
        for pressed in (True, False):
            window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, pressed, 0)
        window.ids.lib.XFlush(window.ids.display)

    def wheel():
        window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
        notch(4)
        # Sideways notches move nothing, and one of them lands between a page joining and its first paint.
        settle = time.monotonic() + 0.05
        while time.monotonic() < settle:
            notch(6)
            time.sleep(0.001)

    def rows(frame):
        """Where each drawn message sits, by its place counted from the newest."""
        count = len(frame['state']['messages'])
        return {count - int(key.rsplit('/', 1)[1]): anchor['rect'][1] / 64
                for key, anchor in frame['anchors'].items() if key.startswith('transcript-message/')}

    before = window.read()
    for _ in range(400):
        wheel()
        after = window.read()
        if len(after['state']['messages']) > held:
            break
        before = after
    else:
        require(False, 'scrolling up never loaded older messages')
    time.sleep(0.4)
    still = rows(window.read())
    shared = set(rows(before)) & set(still)
    require(shared, f'the reader lost their place when older messages joined: {sorted(rows(before))} then {sorted(still)}')
    # One wheel notch may land between the two frames; a jump would be a page of rows.
    moved = {round(still[key] - rows(before)[key]) for key in shared}
    require(max(moved) - min(moved) <= 1 and max(map(abs, moved)) <= 200, f'the transcript jumped: {moved}')
    window.png(out / 'oracle-long-older.png')

    window.ids.move_in_client(window.window, round(left + 4), round((top + bottom) / 2))
    window.ids.button(True)
    window.ids.button(False)
    window.ids.key('Home')
    first = window.wait(lambda f: not f['state']['olderMessages'], 'the Home key did not reach the start')
    require(len(first['state']['messages']) == LONG_HOME_ROWS, 'the whole history is not there')
    order = [int(text.split('.')[0].split()[1]) for _role, text in first['state']['messages']]
    require(order == list(range(LONG_HOME_ROWS)), 'older messages joined out of order or twice')
    window.wait(lambda f: 'transcript-message/0' in f['anchors'], 'the first message is not on screen')
    window.png(out / 'oracle-long-start.png')
    calls = [json.loads(line) for line in log.with_name('composer-calls.jsonl').read_text(encoding='utf-8-sig').splitlines()]
    require(any(call['method'] == 'session.transcript' for call in calls), 'no page was read')
    print(f'Long Oracle opened on {held} of {LONG_HOME_ROWS} messages and paged to the first', flush=True)


def journey(window, out, log):
    label = window.wait(lambda f: 'home-row-label' in f['anchors'], 'Oracle sidebar row did not paint')
    require(label['anchors']['home-row-label']['text'] == {'label': 'Hermes'}, 'sidebar row does not show the main agent\'s configured name')
    if os.environ.get('PARITY_HOME_STEP') == 'subagents':
        subagents_alone(window, out, log)
        return
    if os.environ.get('PARITY_HOME_STEP') == 'opening':
        window.click('noah-home')
        window.state(home=True, session=FORMER_HOME)
        window.click(f'stored:{HOME}')
        window.state(home=False, session=HOME)
        window.click('noah-home')
        window.state(home=True, session=HOME, running=False)
        opening_prompt(window, out, log)
        return
    window.click('noah-home')
    window.state(home=True, session=FORMER_HOME)
    window.click('draft')
    losing_draft = 'Keep this draft on the earlier chat.'
    window.ids.type_ascii(losing_draft)
    window.state(draft=losing_draft)

    window.click(f'stored:{HOME}')
    canonical = window.state(home=False, session=HOME)
    # activeTile is a position in the tab list; anchors are named by tile key.
    canonical_tile = canonical['state']['activeTile']
    canonical_key = canonical['state']['activeKey']
    window.wait(lambda f: f'project-header/{canonical_key}' in f['anchors'],
                'ordinary chat did not display its project label')
    window.click('draft')
    reply = 'Help me review that packaging check.'
    window.ids.type_ascii(reply)
    window.state(draft=reply)

    window.click('noah-home')
    frame = window.state(home=True, session=HOME, draft=reply, activeTile=canonical_tile, activeKey=canonical_key)
    home_headers = {key for key in frame['anchors'] if key.startswith('bot-chat-header/')}
    require(home_headers == {f'bot-chat-header/{canonical_key}'}, 'Home did not render one chat header')
    require(f'project-header/{canonical_key}' not in frame['anchors'], 'Home displayed stale project metadata')
    forbidden = {'noah-thread', 'noah-links', 'noah-chapter', 'noah-feed', 'home-expand'}
    require(not forbidden.intersection(frame['anchors']), 'removed Home controls still paint')
    check_home_history(frame)
    window.png(out / 'shared-home-attention.png')
    (out / 'shared-home-attention.json').write_text(json.dumps(frame, indent=2))
    window.click(f'stored:{FORMER_HOME}')
    window.state(home=False, session=FORMER_HOME, draft=losing_draft)
    window.click('new-chat')
    window.state(home=False)
    window.click('noah-home')
    frame = window.state(home=True, session=HOME, running=False)
    check_home_history(frame)
    window.state(draft=reply)
    window.click('send')
    window.wait(lambda f: ['user', reply] in f['state']['messages']
                and not f['state']['running'] and f['state']['messages'][-1][0] == 'assistant',
                'the normal Home composer could not reply to attention')
    require(window.read()['state']['session'] == HOME, 'reply forked Home')
    calls_path = log.with_name('composer-calls.jsonl')
    require(calls_path.is_file(), 'missing fixture RPC dispatch log')
    calls = [json.loads(line) for line in calls_path.read_text(encoding='utf-8-sig').splitlines()]
    require(not any(c.get('method') == 'session.create' for c in calls), 'Home used client session.create')
    require([c['session_id'] for c in calls if c.get('method') == 'prompt.submit'] == [HOME],
            'fixture did not submit exactly one reply to the canonical Home')
    window.png(out / 'shared-home-replied.png')
    message_time(window, out)
    opening_prompt(window, out, log)

    window.click('draft')
    window.ids.type_ascii(HOME_TASK_PROMPT)
    window.click('send')
    live = window.wait(lambda f: f['state']['home'] and f['state']['running']
                       and ['user', HOME_TASK_PROMPT] in f['state']['messages'],
                       'Home did not display the live user turn')
    quiet(live)
    working_row(window, out)
    docked = subagent_bar(window, out, log, canonical_key)
    window.click('draft')
    window.ids.type_ascii('I can keep writing in Home.')
    window.state(draft='I can keep writing in Home.', running=False)
    subagent_list(window, out, log, canonical_key, docked)
    open_the_task(window, log)
    long_history(window, out, log)

    window.click('sidebar-settings')
    window.click('settings-tab-1')
    window.wait(lambda f: 'prompt-cap-value' in f['anchors'], 'prompt cap did not load')
    window.png(out / 'auto-compact-setting.png')
    window.click('prompt-cap-value')
    window.ids.key('a', 'Control_L')
    window.ids.type_ascii('125000')
    window.click('prompt-cap-save')
    saved = log.with_name('prompt-cap-saved.txt')
    window.wait(lambda _f: saved.exists() and saved.read_text() == '125000',
                'gateway did not receive the changed prompt cap')
    print('Shared Home attention, quiet transcript, and task navigation passed (Oracle row, subagent bar and list)', flush=True)


def opening_prompt(window, out, log):
    """PARITY_HOME_STEP=opening: a new Home thread reloads before the prompt is stored; it stays on screen, once."""
    said = ['user', HOME_OPENING_PROMPT]
    calls_path = log.with_name('composer-calls.jsonl')

    def reads():
        lines = calls_path.read_text(encoding='utf-8-sig').splitlines() if calls_path.is_file() else []
        return sum(json.loads(line)['method'] == 'session.resume' for line in lines)

    before = reads()
    window.click('draft')
    window.ids.type_ascii(HOME_OPENING_PROMPT)
    window.click('send')
    window.wait(lambda f: f['state']['running'] and not f['state']['refreshing'] and reads() > before,
                'Home did not read its transcript again')
    time.sleep(0.5)
    window.png(out / 'home-opening-prompt.png')
    shown = window.read()['state']['messages']
    require(shown.count(said) == 1, f'the sent message is on screen {shown.count(said)} times before it is stored')
    log.with_name('home-opening.release').touch()
    window.click('noah-home')
    settled = window.wait(lambda f: not f['state']['running'] and not f['state']['refreshing']
                          and ['assistant', HOME_OPENING_REPLY] in f['state']['messages'], 'the reply did not arrive')
    count = settled['state']['messages'].count(said)
    require(count == 1, f'the sent message is on screen {count} times once it is stored')
    print('The prompt that opens a new Home thread stays on screen', flush=True)


def quiet(frame):
    require(all(role != 'tool' and 'Synthetic private thinking' not in text
                and 'Synthetic recall result' not in text for role, text in frame['state']['messages']),
            'Home displayed tool or recall activity')
    require(not any(key.startswith(('transcript-thinking', 'activity-tool')) for key in frame['anchors']),
            'Home painted low-level activity')


def subagents_alone(window, out, log):
    """PARITY_HOME_STEP=subagents: Oracle's bar and list alone, with the task asked for from another device."""
    window.click('noah-home')
    window.state(home=True, session=FORMER_HOME)
    window.click(f'stored:{HOME}')
    canonical_key = window.state(home=False, session=HOME)['state']['activeKey']
    log.with_name('home-dispatch.ask').touch()
    window.click('noah-home')
    window.wait(lambda f: f['state']['home'] and f['state']['running'], 'Oracle did not start on the task')
    subagent_list(window, out, log, canonical_key, subagent_bar(window, out, log, canonical_key))
    print("Oracle's subagent bar and list passed", flush=True)


def subagent_bar(window, out, log, canonical_key):
    """Oracle hands a task off: its text box gets the bar. Returns where the text box sits."""
    log.with_name('home-dispatch.release').touch()
    window.click('noah-home')
    active = window.wait(lambda f: not f['state']['running'] and f['state']['activityStack']['allSubagents'] == 1
                         and f'subagent-bar/{canonical_key}' in f['anchors'],
                         'Oracle has no bar for the independently running subagent')
    quiet(active)
    bar = active['anchors'][f'subagent-bar/{canonical_key}']
    require(bar['text']['label'] == '1 Active Subagent', f"wrong subagent count: {bar['text']}")
    composer = apply_rect(active['anchors']['composer-input-surface'])
    require(abs(apply_rect(bar)[3] - composer[1]) <= 1.5, f'the bar is not on the text box: {bar} vs {composer}')
    # The pill shows the activity feed's last sample, read every few seconds, so it may still name the turn
    # that just ended: wait for the sample taken after it.
    def pill(frame):
        return frame['anchors'].get(f'session-activity/{canonical_key}', {}).get('text', {}).get('label', '')
    try:
        waiting = pill(window.wait(lambda f: pill(f).startswith('Waiting on background'), 'the activity pill'))
    except Unavailable:
        raise Unavailable(f'the activity pill reads {pill(window.read() or active)!r}') from None
    require('subagent' not in waiting, f'the activity pill reads {waiting!r}')
    window.png(out / 'shared-home-active-task.png')
    return text_box(active)


def text_box(frame):
    """How far the text box's top and bottom sit above the bottom of its tile."""
    bottom = apply_rect(frame['anchors']['chat'])[3]
    box = apply_rect(frame['anchors']['composer-input-surface'])
    return bottom - box[1], bottom - box[3]


def subagent_list(window, out, log, canonical_key, docked):
    """The list opens the task's own chat, offers no Stop, and goes with the bar when the task ends."""
    window.click(f'subagent-bar/{canonical_key}')
    roster = window.wait(lambda f: f'session-card/{HOME_TASK}' in f['anchors'], 'the subagent list did not list the task')
    time.sleep(0.3)
    card = roster['anchors'][f'session-card/{HOME_TASK}']['text']['action']
    require(card == 'Subagent · Working', f'dispatched row is not a working subagent: {card!r}')
    require(f'activity-stop-subagent-{HOME_TASK}' not in roster['anchors'],
            'an independent session offered a worker Stop')
    window.png(out / 'shared-home-subagents-roster.png')
    window.click(f'session-card/{HOME_TASK}')
    child = check_task_model(window, HOME_TASK_MODEL, HOME_TASK_PROVIDER, 'Claude Opus 5.5 1M')
    require(child['state']['running'], 'the independent subagent stopped when opened')
    require(['user', HOME_TASK_PROMPT] in child['state']['messages'], 'The task did not open its own conversation')
    log.with_name('home-task.release').touch()
    window.click('noah-home')
    # A task that never confirmed its outcome is told in Home; one that finished well is not.
    finished = window.wait(lambda f: ['assistant', HOME_STOPPED_RESULT] in f['state']['messages']
                           and f['state']['activityStack']['allSubagents'] == 0
                           and f'subagent-bar/{canonical_key}' not in f['anchors'],
                           'the subagent bar did not leave after the outcome')
    quiet(finished)
    # Opening the task can add a tile, so the text box is measured within Oracle's own.
    settled = text_box(finished)
    require(settled == docked, f'the composer moved when the subagent finished: {docked} then {settled}')
    require(finished['state']['messages'].count(['assistant', HOME_STOPPED_RESULT]) == 1,
            'Home duplicated the dispatch outcome')
    require(['assistant', HOME_TASK_RESULT] not in finished['state']['messages'], 'Home shows a finish report')
    window.png(out / 'shared-home-task-outcome.png')

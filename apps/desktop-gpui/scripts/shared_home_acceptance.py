"""Real GPUI shared Home: assistant attention, ordinary reply, no auxiliary Home UI."""
import json

from transcript_fixture import FORMER_HOME, HOME, HOME_ATTENTION, HOME_QUESTION, HOME_TASK, HOME_TASK_PROMPT, HOME_TASK_RESULT
from parity_driver import apply_rect, require


def check_home_history(frame):
    require(frame['state']['messages'] == [['user', HOME_QUESTION], ['assistant', HOME_ATTENTION]],
            'Home did not keep its messages on both sides of the hidden marker')
    require(frame['state']['transcriptItems'] == 2, 'Home has an extra transcript scroll item')
    require('home-thread-boundary' not in frame['anchors'], 'the historical Home marker painted')
    require(not any(key.startswith('praxis-') for key in frame['anchors']), 'the removed activity dock painted')


def journey(window, out, log):
    label = window.wait(lambda f: 'home-row-label' in f['anchors'], 'Oracle sidebar row did not paint')
    require(label['anchors']['home-row-label']['text'] == {'label': 'Oracle'}, 'sidebar row is not named Oracle')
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
    window.click('rightbar-toggle')
    panel = window.wait(lambda f: 'rightbar-close' in f['anchors'], 'Home right sidebar did not open')
    require('rightbar-praxis' not in panel['anchors'], 'the removed Praxis tab painted')
    check_home_history(panel)
    window.click('rightbar-close')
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

    def quiet(frame):
        require(all(role != 'tool' and 'Synthetic private thinking' not in text
                    and 'Synthetic recall result' not in text for role, text in frame['state']['messages']),
                'Home displayed tool or recall activity')
        require(not any(key.startswith(('transcript-thinking', 'activity-tool')) for key in frame['anchors']),
                'Home painted low-level activity')

    window.click('draft')
    window.ids.type_ascii(HOME_TASK_PROMPT)
    window.click('send')
    live = window.wait(lambda f: f['state']['home'] and f['state']['running']
                       and ['user', HOME_TASK_PROMPT] in f['state']['messages'],
                       'Home did not display the live user turn')
    quiet(live)
    log.with_name('home-dispatch.release').touch()
    window.click('noah-home')
    active = window.wait(lambda f: not f['state']['running'] and f['state']['activityStack']['thralls'] == 1
                         and f'activity-subagent-count/{canonical_key}' in f['anchors'],
                         'Oracle did not count the independently running Thrall')
    quiet(active)
    require(not any(k.startswith('session-card') for k in active['anchors']),
            'Thrall tabs still dock above the composer')
    count = active['anchors'][f'activity-subagent-count/{canonical_key}']['text']['label']
    require(count == '1 active Thrall', f'wrong Thrall count: {count!r}')
    composer_top = apply_rect(active['anchors']['composer-input-surface'])
    window.png(out / 'shared-home-active-task.png')
    window.click('draft')
    window.ids.type_ascii('I can keep writing in Home.')
    window.state(draft='I can keep writing in Home.', running=False)
    window.click(f'session-activity/{canonical_key}')
    roster = window.wait(lambda f: f'session-card/{HOME_TASK}' in f['anchors'], 'Thralls roster did not list the task')
    card = roster['anchors'][f'session-card/{HOME_TASK}']['text']['action']
    require(card == 'Thrall · Working', f'dispatched row is not a working Thrall: {card!r}')
    require(f'activity-stop-subagent-{HOME_TASK}' not in roster['anchors'],
            'an independent session offered a worker Stop')
    window.png(out / 'shared-home-thralls-roster.png')
    window.click(f'session-card/{HOME_TASK}')
    child = window.state(home=False, session=HOME_TASK, running=True)
    require(['user', HOME_TASK_PROMPT] in child['state']['messages'], 'The task did not open its own conversation')
    log.with_name('home-task.release').touch()
    window.click('noah-home')
    finished = window.wait(lambda f: ['assistant', HOME_TASK_RESULT] in f['state']['messages']
                           and f['state']['activityStack']['thralls'] == 0
                           and f'activity-subagent-count/{canonical_key}' not in f['anchors'],
                           'Oracle did not settle the Thrall count after the outcome')
    quiet(finished)
    require(apply_rect(finished['anchors']['composer-input-surface']) == composer_top,
            'the composer moved when the Thrall finished')
    require(finished['state']['messages'].count(['assistant', HOME_TASK_RESULT]) == 1,
            'Home duplicated the dispatch outcome')
    window.png(out / 'shared-home-task-outcome.png')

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
    print('Shared Home attention, quiet transcript, and task navigation passed (Oracle row, Thrall count and roster)', flush=True)

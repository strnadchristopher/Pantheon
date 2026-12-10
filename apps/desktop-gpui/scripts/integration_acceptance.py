"""Combined round-three surfaces, driven only against the private synthetic backend."""
import json
import time
from parity_driver import apply_rect, require


SAMPLE = '# Review notes\n\nKeep **session ownership** and `raw source`.\n- [ ] Check the narrow layout\n- [x] Preserve the tool result\n\n> The editor stays inside its dock.'


def journey(window, out, log):
    from shell_acceptance import reset_journey_chat, r3_look, shell_look, r3_layout
    from transcript_details_acceptance import select
    from editor_acceptance import draft

    reset_journey_chat(window)
    window.runner.contract['viewports']['integration'] = [1600, 1000]
    window.resize('integration')
    r3_look(window, 'Dark', False)
    select(window, 'transcript-terminal')
    window.click('transcript-tool/terminal')
    window.wait(lambda f: 'transcript-tool-body/terminal' in f['anchors'], 'integrated tool did not expand')

    def capture(name):
        window.ids.move(0, 0)
        time.sleep(.25)
        frame = window.read()
        surface = apply_rect(frame['anchors']['composer-input-surface'])
        chat = apply_rect(frame['anchors']['chat'])
        editor = apply_rect(frame['anchors']['draft'])
        require(abs(surface[0] - chat[0]) <= 1 and abs(surface[2] - chat[2]) <= 1,
                'combined composer lost its edge-to-edge border')
        require(surface[0] <= editor[0] < editor[2] <= surface[2] and editor[3] <= surface[3],
                'live editor escaped the combined composer')
        if 'composer-activity-pill' in frame['anchors']:
            pill = apply_rect(frame['anchors']['composer-activity-pill'])
            require(pill[2] <= surface[2] and pill[3] <= surface[1] + 1,
                    'activity pill overlaps or escapes the composer')
        tiles = r3_layout(frame)[1] or ([chat] if count == 1 else [])
        require(len(tiles) == count and len({round(t[1]) for t in tiles}) == 1,
                'integration specimen is not the requested number of side-by-side tiles')
        window.png(out / (name + '.png'))
        (out / (name + '.json')).write_text(json.dumps(frame))

    def look(name):
        if name == 'artwork':
            window.click('sidebar-settings')
            window.state(overlay='appearance')
            window.click('backdrop-conclave')
            shell_look(window, backdrop='Conclave')
            window.ids.key('Escape')
            window.ready()
        else:
            r3_look(window, 'Walglass' if name == 'glass' else 'Dark', name == 'glass')

    stage = log.with_name('activity-stage')
    for count, sid in enumerate(('transcript-terminal', 'transcript-file', 'transcript-generic'), 1):
        if count > 1:
            select(window, sid, single=False)
            window.click('transcript-tool/' + ('file' if count == 2 else 'generic'))
        window.state(tabs=count)
        window.click('layout-columns')
        # Show the optimistic user row with the real editor already accepting the next draft.
        r3_look(window, 'Dark', False)
        hold = log.with_name('composer-send-hold')
        hold.touch()
        try:
            draft(window, 'Combined integration send ' + str(count))
            window.ids.key('Return')
            window.wait(lambda f: 'composer-send-pending' in f['anchors'] and not f['state']['draft'],
                        'combined send did not paint before its receipt')
            draft(window, SAMPLE)
            capture(f'integration-{count}tiles-pending')
        finally:
            hold.unlink(missing_ok=True)
        window.wait(lambda f: not f['state']['running'] and not (f['state'].get('optimisticSend') or {}).get('visible'),
                    'combined pending send did not settle')
        if count == 1:
            stage.write_text('two')
            draft(window, 'fixture activity')
            window.ids.key('Return')
            window.wait(lambda f: f['state'].get('activityStack', {}).get('subagents') == 2,
                        'combined subagent stack missing')
            draft(window, SAMPLE)
        for appearance in ('dark', 'glass', 'artwork'):
            look(appearance)
            capture(f'integration-{count}tiles-{appearance}')
            # The populated tiles must reflow at every animation frame too.
            window.ids.key('b', 'Control_L', 'Shift_L')
            window.wait(lambda f: f['state']['shell']['sidebarShown'] == 0, 'combined sidebar did not close')
            hold_motion = window.observe.with_suffix('.sidebar-animation-hold')
            hold_motion.touch()
            try:
                window.ids.key('b', 'Control_L', 'Shift_L')
                window.wait(lambda f: f['state']['shell']['sidebarMoving'] and 0 < f['state']['shell']['sidebarShown'] < 340,
                            'populated sidebar did not animate')
                frame = window.read()
                sidebar, tiles = r3_layout(frame)
                require(all(t[0] >= sidebar[2] - 1 for t in tiles), 'populated tiles overlap the sliding sidebar')
                capture(f'integration-{count}tiles-{appearance}-sidebar-mid')
            finally:
                hold_motion.unlink(missing_ok=True)
            window.wait(lambda f: not f['state']['shell']['sidebarMoving'] and f['state']['shell']['sidebarShown'] == 340,
                        'populated sidebar did not settle')
    stage.write_text('finished')
    r3_look(window, 'Walglass', True)
    reset_journey_chat(window)
    window.resize('wide')

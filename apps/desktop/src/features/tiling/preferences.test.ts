import { beforeEach, expect, it } from 'vitest'

import { $tilingSettings, $workspaces, loadTilingPreferences, setTilingSettings } from './preferences'
beforeEach(() => localStorage.clear())
it('copies plugin settings and workspaces once and preserves rollback keys and shortcut IDs', () => {
  localStorage.setItem(
    'hermes.plugin.tiled-sessions.settings',
    JSON.stringify({ layout: 'master', flipped: true, animations: false, master_ratio: 0.66 })
  )
  localStorage.setItem(
    'hermes.plugin.tiled-sessions.workspaces',
    JSON.stringify([{ id: 'ws-one', name: 'Review', layout: 'columns', sessions: ['one', 'two'] }])
  )
  loadTilingPreferences()
  expect($tilingSettings.get()).toMatchObject({
    layout: 'master',
    flipped: true,
    animations: false,
    master_ratio: 0.66
  })
  expect($workspaces.get()[0]).toMatchObject({ name: 'Review', sessions: ['one', 'two'] })
  setTilingSettings({ layout: 'dwindle' })
  loadTilingPreferences()
  expect($tilingSettings.get().layout).toBe('dwindle')
  expect(JSON.parse(localStorage.getItem('hermes.plugin.tiled-sessions.settings')!).layout).toBe('master')
})

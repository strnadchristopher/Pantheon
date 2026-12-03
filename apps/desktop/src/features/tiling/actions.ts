import { PALETTE_AREA } from '@/app/command-palette/contrib'
import { registry } from '@/contrib/registry'
import { KEYBINDS_AREA } from '@/lib/keybinds/actions'

import {
  closeFocused,
  cycleLayout,
  directionAction,
  equalize,
  flipLayout,
  moveFocusedToMain,
  newTile,
  promoteFocused,
  setLayout,
  toggleFullscreen
} from './controller'
import { LAYOUTS } from './engine'
import { $workspacePicker, $workspaces } from './preferences'
import { restoreWorkspace, saveWorkspace } from './workspaces'

export interface TilingAction {
  id: string
  label: string
  defaults: string[]
  run: () => void
}
export const tilingActions: TilingAction[] = [
  ...(['left', 'right', 'up', 'down'] as const).flatMap(dir => [
    { id: `focus-${dir}`, label: `Focus ${dir}`, defaults: [`ctrl+alt+${dir}`], run: () => directionAction(dir) },
    {
      id: `swap-${dir}`,
      label: `Move tile ${dir}`,
      defaults: [`ctrl+alt+shift+${dir}`],
      run: () => directionAction(dir, true)
    }
  ]),
  {
    id: 'new-tile',
    label: 'New chat in a new tile',
    defaults: ['ctrl+alt+enter'],
    run: () => {
      newTile()
    }
  },
  { id: 'close', label: 'Close focused tile', defaults: ['ctrl+alt+w'], run: closeFocused },
  { id: 'cycle-layout', label: 'Next layout', defaults: ['ctrl+alt+space'], run: cycleLayout },
  { id: 'flip', label: 'Flip orientation', defaults: ['ctrl+alt+/'], run: flipLayout },
  { id: 'fullscreen', label: 'Toggle fullscreen tile', defaults: ['ctrl+alt+f'], run: toggleFullscreen },
  { id: 'promote', label: 'Make focused tile the master', defaults: ['ctrl+alt+m'], run: promoteFocused },
  { id: 'equalize', label: 'Re-tile and reset sizes', defaults: ['ctrl+alt+r'], run: equalize },
  {
    id: 'save-workspace',
    label: 'Save open tiles as a workspace',
    defaults: ['ctrl+alt+s'],
    run: () => saveWorkspace()
  },
  {
    id: 'restore-workspace',
    label: 'Restore workspace',
    defaults: ['ctrl+alt+o'],
    run: () => $workspacePicker.set(true)
  },
  { id: 'show-shortcuts', label: 'Show shortcuts', defaults: [], run: () => $workspacePicker.set(true) },
  { id: 'open-in-place', label: 'Move focused session to main', defaults: [], run: moveFocusedToMain },
  ...LAYOUTS.map(layout => ({
    id: `layout-${layout}`,
    label: `Layout: ${layout}`,
    defaults: [],
    run: () => setLayout(layout)
  }))
]

export function installTilingActions(): () => void {
  // Keep the published IDs so existing keybind overrides continue to apply.
  const off = registry.registerMany(
    tilingActions.flatMap(action => {
      const data = {
        ...action,
        id: `tiled-sessions.${action.id}`,
        label: `Tiles: ${action.label}`,
        category: 'view',
        action: `tiled-sessions.${action.id}`
      }

      return [
        { id: `tiling.key.${action.id}`, area: KEYBINDS_AREA, data },
        { id: `tiling.cmd.${action.id}`, area: PALETTE_AREA, data }
      ]
    })
  )

  let workspaceCommands = () => {}

  const syncWorkspaces = () => {
    workspaceCommands()
    workspaceCommands = registry.registerMany(
      $workspaces.get().map(ws => ({
        id: `tiling.workspace.${ws.id}`,
        area: PALETTE_AREA,
        data: {
          id: `tiled-sessions.ws.${ws.id}`,
          label: `Tiles: Restore ${ws.name}`,
          keywords: ['workspace'],
          run: () => {
            void restoreWorkspace(ws.id)
          }
        }
      }))
    )
  }

  const offWorkspaces = $workspaces.subscribe(syncWorkspaces)

  return () => {
    off()
    offWorkspaces()
    workspaceCommands()
  }
}

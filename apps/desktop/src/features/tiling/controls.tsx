import './tiling.css'

import { useStore } from '@nanostores/react'
import { useState } from 'react'

import { KeybindEditor } from '@/app/settings/keybind-settings'
import { ToggleRow } from '@/app/settings/primitives'
import { Button } from '@/components/ui/button'
import { Codicon } from '@/components/ui/codicon'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Input } from '@/components/ui/input'
import { Tip } from '@/components/ui/tooltip'

import { tilingActions } from './actions'
import { flipLayout, retile, setLayout, toggleFullscreen } from './controller'
import { LAYOUTS } from './engine'
import {
  $fullscreen,
  $tilingSettings,
  $workspacePicker,
  $workspaces,
  setTilingSettings,
  setWorkspaces
} from './preferences'
import { restoreWorkspace, saveWorkspace } from './workspaces'

const icons = { grid: 'layout', master: 'layout-sidebar-left', dwindle: 'split-horizontal', columns: 'three-bars' }

export function TilingControls() {
  const s = useStore($tilingSettings),
    fullscreen = useStore($fullscreen)

  return (
    <div aria-label="Session layout" className="tiling-controls" role="group">
      <div aria-label="Tile layout" className="tiling-segment" role="group">
        {s.layouts_enabled.map(layout => (
          <Tip key={layout} label={layout[0].toUpperCase() + layout.slice(1)}>
            <Button
              aria-label={`Layout: ${layout}`}
              aria-pressed={s.layout === layout && !fullscreen}
              onClick={() => setLayout(layout)}
              size="icon"
              variant="ghost"
            >
              <Codicon name={icons[layout]} />
            </Button>
          </Tip>
        ))}
      </div>
      <Tip label="Flip layout">
        <Button aria-label="Flip layout" aria-pressed={s.flipped} onClick={flipLayout} size="icon" variant="ghost">
          <Codicon name="arrow-swap" />
        </Button>
      </Tip>
      <Tip label="Fullscreen tile">
        <Button
          aria-label="Fullscreen tile"
          aria-pressed={Boolean(fullscreen)}
          onClick={toggleFullscreen}
          size="icon"
          variant="ghost"
        >
          <Codicon name="screen-full" />
        </Button>
      </Tip>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button aria-label="Workspaces and tiling settings" size="icon" variant="ghost">
            <Codicon name="ellipsis" />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent>
          <DropdownMenuItem onSelect={() => saveWorkspace()}>Save workspace</DropdownMenuItem>
          <DropdownMenuItem onSelect={() => $workspacePicker.set(true)}>Workspaces and settings…</DropdownMenuItem>
          <DropdownMenuItem onSelect={retile}>Re-tile</DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      <TilingDialog />
    </div>
  )
}

function WorkspaceRow({ id, name }: { id: string; name: string }) {
  const [draft, setDraft] = useState(name)

  return (
    <div className="flex items-center gap-2">
      <Input
        aria-label={`Workspace name: ${name}`}
        onBlur={() =>
          setWorkspaces($workspaces.get().map(w => (w.id === id ? { ...w, name: draft.trim() || name } : w)))
        }
        onChange={e => setDraft(e.target.value)}
        value={draft}
      />
      <Button
        onClick={() => {
          void restoreWorkspace(id)
          $workspacePicker.set(false)
        }}
        variant="outline"
      >
        Restore
      </Button>
      <Button
        aria-label={`Update workspace: ${name}`}
        onClick={() => saveWorkspace(name, id)}
        size="icon"
        variant="ghost"
      >
        <Codicon name="save" />
      </Button>
      <Button
        aria-label={`Delete workspace: ${name}`}
        onClick={() => setWorkspaces($workspaces.get().filter(w => w.id !== id))}
        size="icon"
        variant="ghost"
      >
        <Codicon name="trash" />
      </Button>
    </div>
  )
}

export function TilingDialog() {
  const open = useStore($workspacePicker),
    workspaces = useStore($workspaces)

  return (
    <Dialog onOpenChange={value => $workspacePicker.set(value)} open={open}>
      <DialogContent className="max-h-[85vh] overflow-y-auto">
        <DialogHeader>
          <DialogTitle>Session tiling</DialogTitle>
        </DialogHeader>
        <h3>Saved workspaces</h3>
        {workspaces.map(w => (
          <WorkspaceRow id={w.id} key={w.id} name={w.name} />
        ))}
        <Button onClick={() => saveWorkspace()} variant="outline">
          Save current workspace
        </Button>
        <TilingPreferences />
      </DialogContent>
    </Dialog>
  )
}

export function TilingPreferences() {
  const s = useStore($tilingSettings)

  const toggles = [
    ['auto_tile', 'Auto-tile on open and close'],
    ['animations', 'Animate tiles'],
    ['follow_orientation', 'Follow window orientation'],
    ['plus_new_tile', 'Strip + opens a tile'],
    ['new_key_tile', 'New chat opens a tile']
  ] as const

  return (
    <div className="space-y-3" data-slot="tiling-settings">
      <h3>Layouts</h3>
      {LAYOUTS.map(layout => (
        <ToggleRow
          checked={s.layouts_enabled.includes(layout)}
          key={layout}
          label={layout[0].toUpperCase() + layout.slice(1)}
          onChange={on => {
            const enabled = on
              ? LAYOUTS.filter(l => l === layout || s.layouts_enabled.includes(l))
              : s.layouts_enabled.filter(l => l !== layout)

            if (enabled.length) {
              setTilingSettings({
                layouts_enabled: enabled,
                layout: enabled.includes(s.layout) ? s.layout : enabled[0]
              })
              retile()
            }
          }}
        />
      ))}
      {toggles.map(([key, label]) => (
        <ToggleRow
          checked={s[key]}
          key={key}
          label={label}
          onChange={on => {
            setTilingSettings({ [key]: on })

            if (key === 'auto_tile' && on) {
              retile()
            }
          }}
        />
      ))}
      <ToggleRow
        checked={s.click === 'new-tile'}
        label="Click a session to open a tile"
        onChange={on => setTilingSettings({ click: on ? 'new-tile' : 'replace' })}
      />
      <label className="flex justify-between">
        Split target
        <select
          onChange={e => setTilingSettings({ split_target: e.target.value as 'largest' | 'focused' })}
          value={s.split_target}
        >
          <option value="largest">Largest</option>
          <option value="focused">Focused</option>
        </select>
      </label>
      <label className="flex justify-between">
        Replace modifier
        <select
          onChange={e => setTilingSettings({ replace_modifier: e.target.value as 'alt' | 'shift' })}
          value={s.replace_modifier}
        >
          <option value="alt">Alt</option>
          <option value="shift">Shift</option>
        </select>
      </label>
      <label className="flex justify-between">
        Maximum tiles
        <Input
          className="w-20"
          max={16}
          min={1}
          onChange={e => setTilingSettings({ max_tiles: Number(e.target.value) })}
          type="number"
          value={s.max_tiles}
        />
      </label>
      <label className="flex justify-between">
        Master size
        <select
          onChange={e => {
            setTilingSettings({ master_preset: Number(e.target.value), master_ratio: Number(e.target.value) })
            setLayout('master')
          }}
          value={s.master_preset}
        >
          {[0.5, 0.55, 0.6, 0.66].map(r => (
            <option key={r} value={r}>
              {Math.round(r * 100)}%
            </option>
          ))}
        </select>
      </label>
      <h3>Keyboard shortcuts</h3>
      {tilingActions.map(a => (
        <KeybindEditor actionId={`tiled-sessions.${a.id}`} key={a.id} label={a.label} />
      ))}
    </div>
  )
}

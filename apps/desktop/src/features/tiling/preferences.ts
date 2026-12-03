import { atom } from 'nanostores'

import { readKey, writeKey } from '@/lib/storage'
import type { SessionProfileRoute } from '@/store/session-request-router'

import { isLayout, LAYOUTS, type TileLayout } from './engine'

export interface TilingSettings {
  layout: TileLayout
  layouts_enabled: TileLayout[]
  master_ratio: number
  master_preset: number
  auto_tile: boolean
  animations: boolean
  follow_orientation: boolean
  split_target: 'largest' | 'focused'
  max_tiles: number
  click: 'new-tile' | 'replace'
  plus_new_tile: boolean
  new_key_tile: boolean
  replace_modifier: 'alt' | 'shift'
  flipped: boolean
}
export interface SavedWorkspace {
  id: string
  name: string
  layout: TileLayout
  sessions: string[]
  routes?: Record<string, SessionProfileRoute>
  flipped?: boolean
  masterRatio?: number
}
export const DEFAULTS: TilingSettings = {
  layout: 'grid',
  layouts_enabled: [...LAYOUTS],
  master_ratio: 0.55,
  master_preset: 0.55,
  auto_tile: true,
  animations: true,
  follow_orientation: true,
  split_target: 'largest',
  max_tiles: 8,
  click: 'new-tile',
  plus_new_tile: true,
  new_key_tile: true,
  replace_modifier: 'alt',
  flipped: false
}
export const $tilingSettings = atom<TilingSettings>(DEFAULTS)
export const $workspaces = atom<SavedWorkspace[]>([])
export const $workspacePicker = atom(false)
export const $fullscreen = atom<string | null>(null)

const prefix = 'hermes.desktop.tiling.global.v1.'

function read(name: string): unknown {
  const raw = readKey(prefix + name) ?? readKey(`hermes.plugin.tiled-sessions.${name}`)

  if (raw === null) {
    return null
  }

  try {
    return JSON.parse(raw)
  } catch {
    return null
  }
}

export function parseSettings(raw: unknown): TilingSettings {
  const s = raw && typeof raw === 'object' ? (raw as Record<string, unknown>) : {}
  const result = { ...DEFAULTS }

  for (const key of [
    'auto_tile',
    'animations',
    'follow_orientation',
    'plus_new_tile',
    'new_key_tile',
    'flipped'
  ] as const) {
    if (typeof s[key] === 'boolean') {
      result[key] = s[key]
    }
  }

  if (isLayout(s.layout)) {
    result.layout = s.layout
  }

  const enabled = Array.isArray(s.layouts_enabled)
    ? LAYOUTS.filter(l => (s.layouts_enabled as unknown[]).includes(l))
    : []

  if (enabled.length) {
    result.layouts_enabled = enabled
  }

  for (const key of ['master_ratio', 'master_preset'] as const) {
    if (typeof s[key] === 'number' && Number.isFinite(s[key])) {
      result[key] = Math.min(0.85, Math.max(0.15, s[key]))
    }
  }

  if (typeof s.max_tiles === 'number' && Number.isFinite(s.max_tiles)) {
    result.max_tiles = Math.min(16, Math.max(1, Math.round(s.max_tiles)))
  }

  if (s.split_target === 'focused') {
    result.split_target = 'focused'
  }

  if (s.click === 'replace') {
    result.click = 'replace'
  }

  if (s.replace_modifier === 'shift') {
    result.replace_modifier = 'shift'
  }

  return result
}

export function parseWorkspaces(raw: unknown): SavedWorkspace[] {
  if (!Array.isArray(raw)) {
    return []
  }

  return raw
    .filter((w): w is SavedWorkspace =>
      Boolean(w && typeof w.id === 'string' && typeof w.name === 'string' && Array.isArray(w.sessions))
    )
    .map(w => ({
      ...w,
      layout: isLayout(w.layout) ? w.layout : 'grid',
      sessions: [...new Set(w.sessions.filter((id): id is string => typeof id === 'string' && Boolean(id)))]
    }))
}

/** Migration is copy-once. Keep legacy keys intact for rollback to the plugin build.
 * Settings are app-wide; workspace entries capture each session's owning route. */
export function loadTilingPreferences(): void {
  $tilingSettings.set(parseSettings(read('settings')))
  $workspaces.set(parseWorkspaces(read('workspaces')))
  const fullscreen = read('fullscreen')
  $fullscreen.set(typeof fullscreen === 'string' ? fullscreen : null)
  persistSettings($tilingSettings.get())
  setWorkspaces($workspaces.get())
}

function persistSettings(settings: TilingSettings): void {
  writeKey(prefix + 'settings', JSON.stringify(settings))
}

export function setTilingSettings(patch: Partial<TilingSettings>): void {
  const settings = parseSettings({ ...$tilingSettings.get(), ...patch })
  $tilingSettings.set(settings)
  persistSettings(settings)
}

export function setWorkspaces(workspaces: SavedWorkspace[]): void {
  $workspaces.set(workspaces)
  writeKey(prefix + 'workspaces', JSON.stringify(workspaces))
}

export function transformWorkspaceOwners(
  transform: (owner: SessionProfileRoute) => SessionProfileRoute | undefined
): void {
  const raw = read('workspaces')
  const workspaces = parseWorkspaces(raw)

  if (!workspaces.length) {
    return
  }

  setWorkspaces(
    workspaces.map(ws => {
      const routes: NonNullable<SavedWorkspace['routes']> = {}

      const sessions = ws.sessions.filter(id => {
        const route = ws.routes?.[id]

        if (!route) {
          return true
        }

        const next = transform(route)

        if (!next) {
          return false
        }

        routes[id] = next

        return true
      })

      return { ...ws, routes, sessions }
    })
  )
}

export function persistFullscreen(value: string | null): void {
  writeKey(prefix + 'fullscreen', JSON.stringify(value))
}

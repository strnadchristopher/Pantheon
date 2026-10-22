import fs from 'node:fs'
import { lstat, readFile } from 'node:fs/promises'
import path from 'node:path'

export interface WalGlassPalette {
  accent: string
  background: string
  foreground: string
  selection_contrast: number
  selection_text: string
  surface: string
  worst_case_body_contrast: number
}

const PALETTE_RELATIVE_PATH = path.join('.local', 'share', 'wal-glass', 'palette.json')
const MAX_PALETTE_BYTES = 8 * 1024

const REQUIRED_KEYS = new Set([
  'accent',
  'background',
  'foreground',
  'selection_contrast',
  'selection_text',
  'surface',
  'worst_case_body_contrast'
])

const OPAQUE_HEX = /^#[0-9a-f]{6}$/i

export const walGlassPalettePath = (homeDir: string): string => path.join(homeDir, PALETTE_RELATIVE_PATH)

function relativeLuminance(color: string): number {
  const channels = [1, 3, 5].map(offset => Number.parseInt(color.slice(offset, offset + 2), 16) / 255)
  const linear = channels.map(channel => (channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4))

  return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]
}

function contrastRatio(a: string, b: string): number {
  const [lighter, darker] = [relativeLuminance(a), relativeLuminance(b)].sort((x, y) => y - x)

  return (lighter + 0.05) / (darker + 0.05)
}

export function parseWalGlassPalette(raw: string): WalGlassPalette | null {
  if (Buffer.byteLength(raw, 'utf8') > MAX_PALETTE_BYTES) {return null}

  try {
    const value: unknown = JSON.parse(raw)

    if (!value || typeof value !== 'object' || Array.isArray(value)) {return null}

    const record = value as Record<string, unknown>
    const keys = Object.keys(record)

    if (keys.length !== REQUIRED_KEYS.size || keys.some(key => !REQUIRED_KEYS.has(key))) {return null}

    const colors = ['accent', 'background', 'foreground', 'selection_text', 'surface'] as const

    if (colors.some(key => typeof record[key] !== 'string' || !OPAQUE_HEX.test(record[key]))) {return null}

    const selectionContrast = record.selection_contrast
    const bodyContrast = record.worst_case_body_contrast

    if (
      typeof selectionContrast !== 'number' ||
      !Number.isFinite(selectionContrast) ||
      selectionContrast < 4.5 ||
      selectionContrast > 21 ||
      typeof bodyContrast !== 'number' ||
      !Number.isFinite(bodyContrast) ||
      bodyContrast < 4.5 ||
      bodyContrast > 21
    ) {
      return null
    }

    const palette = record as unknown as WalGlassPalette

    if (
      contrastRatio(palette.accent, palette.selection_text) < 4.5 ||
      contrastRatio(palette.background, palette.foreground) < 4.5 ||
      contrastRatio(palette.surface, palette.foreground) < 4.5
    ) {
      return null
    }

    return { ...palette }
  } catch {
    return null
  }
}

type ReadResult = { kind: 'missing' | 'invalid' } | { kind: 'valid'; palette: WalGlassPalette }

async function readFixedPalette(filePath: string): Promise<ReadResult> {
  try {
    const info = await lstat(filePath)

    if (!info.isFile() || info.isSymbolicLink() || info.size > MAX_PALETTE_BYTES) {return { kind: 'invalid' }}
    const raw = await readFile(filePath)

    if (raw.byteLength > MAX_PALETTE_BYTES) {return { kind: 'invalid' }}
    const palette = parseWalGlassPalette(raw.toString('utf8'))

    return palette ? { kind: 'valid', palette } : { kind: 'invalid' }
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === 'ENOENT' ? { kind: 'missing' } : { kind: 'invalid' }
  }
}

export interface WalGlassPaletteWatcher {
  close: () => void
  current: () => WalGlassPalette | null
  read: () => Promise<WalGlassPalette | null>
}

export function createWalGlassPaletteWatcher(options: {
  debounceMs?: number
  homeDir: string
  onChange: (palette: WalGlassPalette | null) => void
}): WalGlassPaletteWatcher {
  const filePath = walGlassPalettePath(options.homeDir)
  const directory = path.dirname(filePath)
  const filename = path.basename(filePath)
  const debounceMs = options.debounceMs ?? 60
  let lastGood: WalGlassPalette | null = null
  let closed = false
  let timer: NodeJS.Timeout | null = null

  const read = async (): Promise<WalGlassPalette | null> => {
    const result = await readFixedPalette(filePath)

    if (result.kind === 'valid') {lastGood = result.palette}

    return result.kind === 'valid' ? result.palette : null
  }

  const refresh = async () => {
    if (closed) {return}
    const result = await readFixedPalette(filePath)

    if (closed || result.kind === 'invalid') {return}
    const next = result.kind === 'valid' ? result.palette : null

    if (JSON.stringify(next) === JSON.stringify(lastGood)) {return}
    lastGood = next
    options.onChange(next)
  }

  const schedule = () => {
    if (closed) {return}

    if (timer) {clearTimeout(timer)}
    timer = setTimeout(() => {
      timer = null
      void refresh()
    }, debounceMs)
  }

  let watcher: fs.FSWatcher | null = null

  try {
    watcher = fs.watch(directory, (_event, changed) => {
      if (!changed || changed.toString() === filename) {schedule()}
    })
    watcher.on('error', () => watcher?.close())
  } catch {
    // The fixed directory can be absent on machines without WalGlass. A read
    // still returns null; the next app launch attaches after WalGlass creates it.
  }

  return {
    read,
    current: () => lastGood,
    close: () => {
      closed = true

      if (timer) {clearTimeout(timer)}
      timer = null
      watcher?.close()
      watcher = null
    }
  }
}

interface IpcMainLike {
  handle: (channel: string, listener: () => unknown) => void
  removeHandler: (channel: string) => void
}

interface RendererWindowLike {
  isDestroyed: () => boolean
  webContents: { send: (channel: string, value: unknown) => void }
}

export function installWalGlassThemeIpc(options: {
  allWindows: () => RendererWindowLike[]
  homeDir: string
  ipcMain: IpcMainLike
}): { close: () => void } {
  const channel = 'hermes:walglass:get'

  const watcher = createWalGlassPaletteWatcher({
    homeDir: options.homeDir,
    onChange: palette => {
      for (const window of options.allWindows()) {
        if (!window.isDestroyed()) {window.webContents.send('hermes:walglass:changed', palette)}
      }
    }
  })

  options.ipcMain.handle(channel, () => watcher.read())

  return {
    close: () => {
      watcher.close()
      options.ipcMain.removeHandler(channel)
    }
  }
}

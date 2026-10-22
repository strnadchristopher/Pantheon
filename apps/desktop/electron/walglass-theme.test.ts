import { mkdir, rename, unlink, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import path from 'node:path'

import { afterEach, describe, expect, it } from 'vitest'

import { createWalGlassPaletteWatcher, installWalGlassThemeIpc, parseWalGlassPalette, walGlassPalettePath } from './walglass-theme'

const VALID = {
  background: '#0c1318',
  surface: '#1c2329',
  foreground: '#f5f6f8',
  accent: '#6aa2d4',
  selection_text: '#06090a',
  selection_contrast: 7.35,
  worst_case_body_contrast: 10.14
}

const cleanups: Array<() => void> = []

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) {cleanup()}
})

async function fixtureHome(label: string): Promise<string> {
  const home = path.join(tmpdir(), `hermes-walglass-${process.pid}-${label}-${Date.now()}`)
  await mkdir(path.dirname(walGlassPalettePath(home)), { recursive: true })

  return home
}

async function eventually(assertion: () => void, timeoutMs = 2_000): Promise<void> {
  const deadline = Date.now() + timeoutMs

  while (Date.now() < deadline) {
    try {
      assertion()

      return
    } catch {
      await new Promise(resolve => setTimeout(resolve, 20))
    }
  }

  assertion()
}

describe('WalGlass palette parser', () => {
  it('accepts the bounded generated schema and rejects malformed or translucent colors', () => {
    expect(parseWalGlassPalette(JSON.stringify(VALID))).toEqual(VALID)
    expect(parseWalGlassPalette('{')).toBeNull()
    expect(parseWalGlassPalette(JSON.stringify({ ...VALID, foreground: '#ffffff80' }))).toBeNull()
    expect(parseWalGlassPalette(JSON.stringify({ ...VALID, selection_contrast: 1 }))).toBeNull()
    expect(parseWalGlassPalette(JSON.stringify({ ...VALID, extra: '#ffffff' }))).toBeNull()
  })
})

describe('WalGlass fixed-file watcher', () => {
  it('exposes only the fixed palette, broadcasts deletion fallback and removes IPC on close', async () => {
    const home = await fixtureHome('ipc')
    const palettePath = walGlassPalettePath(home)
    await writeFile(palettePath, JSON.stringify(VALID))
    const handlers = new Map<string, () => unknown>()
    const messages: unknown[] = []
    const runtime = installWalGlassThemeIpc({
      homeDir: home,
      ipcMain: {
        handle: (channel, listener) => { handlers.set(channel, listener) },
        removeHandler: channel => { handlers.delete(channel) }
      },
      allWindows: () => [
        { isDestroyed: () => false, webContents: { send: (channel, value) => messages.push([channel, value]) } },
        { isDestroyed: () => true, webContents: { send: () => { throw new Error('destroyed window') } } }
      ]
    })
    cleanups.push(runtime.close)
    expect(await handlers.get('hermes:walglass:get')!()).toEqual(VALID)
    await unlink(palettePath)
    await eventually(() => expect(messages).toEqual([['hermes:walglass:changed', null]]))
    runtime.close()
    expect(handlers.size).toBe(0)
    await writeFile(palettePath, JSON.stringify(VALID))
    await new Promise(resolve => setTimeout(resolve, 100))
    expect(messages).toHaveLength(1)
  })

  it('follows atomic replacements and retains the last good palette across malformed writes', async () => {
    const home = await fixtureHome('replace')
    const palettePath = walGlassPalettePath(home)
    await writeFile(palettePath, JSON.stringify(VALID))
    const changes: unknown[] = []

    const watcher = createWalGlassPaletteWatcher({
      homeDir: home,
      debounceMs: 10,
      onChange: value => changes.push(value)
    })

    cleanups.push(() => watcher.close())

    expect(await watcher.read()).toEqual(VALID)

    const replacement = { ...VALID, accent: '#d48b6a' }
    await writeFile(`${palettePath}.tmp`, JSON.stringify(replacement))
    await rename(`${palettePath}.tmp`, palettePath)
    await eventually(() => expect(changes).toContainEqual(replacement))

    const count = changes.length
    await writeFile(`${palettePath}.tmp`, '{malformed')
    await rename(`${palettePath}.tmp`, palettePath)
    await new Promise(resolve => setTimeout(resolve, 80))
    expect(changes).toHaveLength(count)
    expect(watcher.current()).toEqual(replacement)
  })

  it('returns null when initially absent or malformed, then publishes a valid creation', async () => {
    const home = await fixtureHome('missing')
    const palettePath = walGlassPalettePath(home)
    const changes: unknown[] = []

    const watcher = createWalGlassPaletteWatcher({
      homeDir: home,
      debounceMs: 10,
      onChange: value => changes.push(value)
    })

    cleanups.push(() => watcher.close())

    expect(await watcher.read()).toBeNull()
    await writeFile(palettePath, '{bad')
    expect(await watcher.read()).toBeNull()

    await writeFile(`${palettePath}.tmp`, JSON.stringify(VALID))
    await rename(`${palettePath}.tmp`, palettePath)
    await eventually(() => expect(changes).toEqual([VALID]))
  })
})

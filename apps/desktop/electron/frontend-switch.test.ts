import { mkdtempSync, readFileSync } from 'node:fs'
import os from 'node:os'
import path from 'node:path'

import { describe, expect, it } from 'vitest'

import { applyLauncher, desktopEntryFile, electronExe, nativeExe, preferenceFile } from './frontend-switch'

describe('frontend switch', () => {
  it('points the Linux launcher at the chosen app and records the preference', () => {
    const layout = { data: mkdtempSync(path.join(os.tmpdir(), 'frontend-switch-')), windows: false }

    applyLauncher(layout, 'native', () => {
      throw new Error('no Windows shortcut on Linux')
    })
    expect(readFileSync(preferenceFile(layout), 'utf8')).toBe('native')
    expect(readFileSync(desktopEntryFile(layout), 'utf8')).toContain(`Exec=${nativeExe(layout)}`)

    applyLauncher(layout, 'electron', () => undefined)
    expect(readFileSync(preferenceFile(layout), 'utf8')).toBe('electron')
    expect(readFileSync(desktopEntryFile(layout), 'utf8')).toContain(`Exec=${electronExe(layout)}`)
  })

  it('uses the Hermes-Fork layout on Windows and delegates the shortcut', () => {
    const layout = { data: mkdtempSync(path.join(os.tmpdir(), 'frontend-switch-')), windows: true }
    let wrote = 0

    applyLauncher(layout, 'native', () => (wrote += 1))
    expect(wrote).toBe(1)
    expect(preferenceFile(layout)).toBe(path.join(layout.data, 'Hermes-Fork', 'frontend'))
    expect(nativeExe(layout)).toContain(path.join('Hermes-Fork', 'gpui', 'current'))
  })
})

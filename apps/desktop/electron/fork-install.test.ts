import { execFile } from 'node:child_process'
import { promisify } from 'node:util'
import { mkdtempSync, mkdirSync, writeFileSync, chmodSync, readlinkSync, readFileSync, rmSync } from 'node:fs'
import path from 'node:path'
import { describe, expect, it } from 'vitest'

describe('atomic fork installer', () => {
  it('verifies before rotating and retains the complete former release', async () => {
    const root = mkdtempSync(path.join(process.cwd(), '.cache-fork-install-'))
    const state = path.join(root, 'state')
    const script = path.resolve('../../scripts/desktop-fork/install')
    const fixture = (name: string, markers = true) => {
      const dir = path.join(root, name)
      mkdirSync(path.join(dir, 'resources'), { recursive: true })
      writeFileSync(path.join(dir, 'Hermes'), '#!/bin/sh\nexit 0\n')
      chmodSync(path.join(dir, 'Hermes'), 0o700)
      writeFileSync(path.join(dir, 'resources/app.asar'), `archive ${name}`)
      const dist = path.join(dir, 'resources/app.asar.unpacked/dist')
      mkdirSync(path.join(dist, 'assets'), { recursive: true })
      writeFileSync(path.join(dist, 'electron-main.mjs'), markers ? 'hermes:walglass:get' : 'invalid')
      writeFileSync(path.join(dist, 'assets/renderer.js'), markers ? 'hermes.desktop.tiling.global.v1.' : 'invalid')
      return dir
    }
    const install = (dir: string) =>
      promisify(execFile)('bash', [script, dir], { env: { ...process.env, DESKTOP_FORK_STATE_DIR: state } })
    try {
      await install(fixture('first'))
      const original = readlinkSync(path.join(state, 'current'))
      await expect(install(fixture('bad', false))).rejects.toThrow()
      expect(readlinkSync(path.join(state, 'current'))).toBe(original)
      await install(fixture('second'))
      expect(readlinkSync(path.join(state, 'previous'))).toBe(original)
      expect(readFileSync(path.join(state, 'current/resources/app.asar'), 'utf8')).toContain('second')
      expect(readFileSync(path.join(state, 'previous/resources/app.asar'), 'utf8')).toContain('first')
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })
})

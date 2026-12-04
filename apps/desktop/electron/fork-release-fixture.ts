import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { chmodSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import path from 'node:path'

import type { ForkRelease } from './fork-release-manifest'

export function forkReleaseFixture(root: string, base: string, commit = 'a'.repeat(40), minute = '0400') {
  const buildId = `20261206.${minute}-${commit.slice(0, 12)}`
  const builtAt = '2026-12-06T04:00:00Z'
  const app = path.join(root, buildId)
  const resources = path.join(app, 'resources')
  const dist = path.join(resources, 'app.asar.unpacked', 'dist')
  mkdirSync(path.join(dist, 'assets'), { recursive: true })
  const exe = path.join(app, 'Hermes')
  writeFileSync(exe, '#!/bin/sh\nexit 0\n')
  chmodSync(exe, 0o700)
  writeFileSync(path.join(resources, 'app.asar'), 'fixture')
  writeFileSync(path.join(resources, 'fork-build.json'), JSON.stringify({ buildId, commit, builtAt }))
  writeFileSync(path.join(dist, 'electron-main.mjs'), 'hermes:walglass:get')
  writeFileSync(path.join(dist, 'assets/renderer.js'), 'hermes.desktop.tiling.global.v1.')
  const archive = path.join(root, `${buildId}.tar.gz`)
  execFileSync('tar', ['-czf', archive, '-C', app, '.'], { stdio: 'ignore' })
  const bytes = new Uint8Array(readFileSync(archive))
  const asset = (name: string) => ({
    name,
    url: `${base}/${name}`,
    size: bytes.length,
    sha256: createHash('sha256').update(bytes).digest('hex')
  })
  const release: ForkRelease = {
    buildId,
    commit,
    publishedAt: builtAt,
    assets: {
      'linux-x64': asset(`Hermes-fork-${buildId}-linux-x64.tar.gz`),
      'win32-x64': asset(`Hermes-fork-${buildId}-win32-x64.zip`)
    }
  }
  return { app, bytes, release }
}

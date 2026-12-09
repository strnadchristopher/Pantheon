import { readlinkSync } from 'node:fs'
import * as fs from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { forkReleaseFixture } from './fork-release-fixture'
import { flipForkPointers, installForkRelease } from './fork-release-install'
import { isNewerBuild, parseForkRelease } from './fork-release-manifest'
import { forkRestartTarget, ForkUpdater } from './fork-update'

describe.runIf(process.platform === 'linux')('fork release updater', () => {
  let root: string
  let current: string
  let releases: string

  beforeEach(async () => {
    root = await fs.mkdtemp(path.join(os.tmpdir(), 'fork-release-unit-'))
    releases = path.join(root, 'releases')
    current = path.join(root, 'current')
    await fs.mkdir(path.join(releases, 'build-original'), { recursive: true })
    await fs.symlink('releases/build-original', current)
  })
  afterEach(async () => fs.rm(root, { force: true, recursive: true }))

  it.each(['Pantheon', 'hermes-agent'])('installs an update from the Pantheon feed with %s asset URLs', async repo => {
    const buildId = '20261206.0400-aaaaaaaaaaaa'
    const { bytes, release } = forkReleaseFixture(
      root, `https://github.com/strnadchristopher/${repo}/releases/download/fork-${buildId}`
    )
    const feed = 'https://github.com/strnadchristopher/Pantheon/releases/latest/download/latest.json'
    const asset = release.assets['linux-x64']
    const fetch = vi.fn(async (url: URL | Request | string) => {
      if (url === feed) {
        return Response.json(release)
      }

      if (url === asset.url) {
        return new Response(bytes)
      }

      throw new Error(`Unexpected URL: ${url}`)
    })
    const updater = new ForkUpdater({
      platform: 'linux',
      home: root,
      root,
      resources: path.join(root, 'absent'),
      argv: [],
      fetch,
      publish: vi.fn(),
      restartBlocked: () => false,
      restart: vi.fn()
    })

    await updater.check()
    expect(updater.status()).toEqual({ phase: 'available', buildId })
    await updater.act()
    expect(updater.status()).toEqual({ phase: 'ready_to_restart', buildId, waiting: false })
    expect(fetch.mock.calls.map(([url]) => url)).toEqual([feed, asset.url])
    expect(await fs.realpath(current)).toBe(path.join(releases, buildId))
  })

  it('validates the complete feed and detects old and unidentified builds', () => {
    const { release } = forkReleaseFixture(root, 'https://example.invalid')
    expect(parseForkRelease(release)).toEqual(release)
    const linux = release.assets['linux-x64']
    for (const invalid of [
      { ...release, buildId: '../current' },
      { ...release, commit: 'b'.repeat(40) },
      { ...release, publishedAt: 'unknown' },
      { ...release, assets: { 'linux-x64': linux } },
      ...[{ size: '1' }, { size: -1 }, { sha256: 'bad' }, { name: '../bad.tar.gz' }, { url: 'file:///tmp/bad' }].map(
        patch => ({ ...release, assets: { ...release.assets, 'linux-x64': { ...linux, ...patch } } })
      )
    ])
      {expect(() => parseForkRelease(invalid)).toThrow()}
    expect(isNewerBuild(release.buildId)).toBe(true)
    expect(isNewerBuild(release.buildId, release.buildId)).toBe(false)
    expect(isNewerBuild(release.buildId, release.buildId.replace('0400', '0359'))).toBe(true)
    expect(isNewerBuild(release.buildId, release.buildId.replace('0400', '0401'))).toBe(false)
  })

  it('ignores native GPUI and future client keys without changing Electron selection', () => {
    const { release } = forkReleaseFixture(root, 'https://example.invalid')
    const shared = { ...release, assets: { ...release.assets,
      'win32-x64-gpui': { name: 'Hermes-gpui-native.zip' },
      'linux-x64-gpui': null, 'future-client': false } }
    expect(parseForkRelease(shared)).toEqual(release)
    expect(parseForkRelease(shared).assets['win32-x64'].name).toContain('Hermes-fork-')
  })

  it('rejects bad size and hash without touching the current release', async () => {
    const { bytes, release } = forkReleaseFixture(root, 'https://example.invalid')
    const original = { ...release.assets['linux-x64'] }
    for (const patch of [{ size: bytes.length - 1 }, { size: bytes.length + 1 }, { sha256: 'b'.repeat(64) }]) {
      release.assets['linux-x64'] = { ...original, ...patch }
      await expect(
        installForkRelease({
          root,
          platform: 'linux',
          release,
          fetchAsset: async () => new Response(bytes),
          progress: vi.fn()
        })
      ).rejects.toThrow(/size|checksum/)
      expect(await fs.readlink(current)).toBe('releases/build-original')
      expect(await fs.readdir(releases)).toEqual(['build-original'])
    }
  })

  it('rotates real Linux symlinks and prunes the old release', async () => {
    const first = forkReleaseFixture(root, 'https://example.invalid')
    const second = forkReleaseFixture(root, 'https://example.invalid', 'b'.repeat(40), '0401')
    for (const { bytes, release } of [first, second]) {
      await installForkRelease({
        root,
        platform: 'linux',
        release,
        fetchAsset: async () => new Response(bytes),
        progress: vi.fn()
      })
      expect(await fs.realpath(current)).toBe(path.join(releases, release.buildId))
    }
    expect(await fs.realpath(path.join(root, 'previous'))).toBe(path.join(releases, first.release.buildId))
    expect((await fs.readdir(releases)).sort()).toEqual([first.release.buildId, second.release.buildId])
  })

  it('uses directory junctions and rolls back previous when the Windows current swap fails', async () => {
    const stage = await fs.mkdtemp(path.join(root, '.stage-'))
    const previous = path.join(root, 'previous')
    await fs.symlink('releases/build-older', previous)
    const replaceJunction = vi.fn(async (candidate: string, pointer: string) => {
      if (pointer === current) {throw new Error('swap failed')}
      await fs.rename(candidate, pointer) // Models an atomic NTFS reparse replacement.
    })
    const symlink = vi.fn<typeof fs.symlink>(async (target, link) => fs.symlink(target, link))
    const destination = path.join(releases, 'next')
    const writeShortcut = vi.fn()
    await expect(
      flipForkPointers(root, stage, 'win32', destination, { ...fs, symlink, replaceJunction }, writeShortcut)
    ).rejects.toThrow('swap failed')
    expect(writeShortcut).not.toHaveBeenCalled()
    expect(await fs.readlink(current)).toBe('releases/build-original')
    expect(path.resolve(root, await fs.readlink(previous))).toBe(path.join(releases, 'build-older'))
    expect(replaceJunction.mock.calls.map(([, pointer]) => pointer)).toEqual([previous, current, previous])
    expect(symlink.mock.calls.map(([, , kind]) => kind)).toEqual(['junction', 'junction', 'junction'])
  })

  it('writes the shortcut after the current flip and restores both pointers if writing fails', async () => {
    const stage = await fs.mkdtemp(path.join(root, '.stage-'))
    const destination = path.join(releases, 'next')
    const previous = path.join(root, 'previous')
    await fs.symlink('releases/build-older', previous)
    const io = {
      ...fs,
      replaceJunction: fs.rename,
      symlink: vi.fn<typeof fs.symlink>((target, link) => fs.symlink(target, link))
    }
    const writeShortcut = vi.fn(() => {
      expect(readlinkSync(current)).toBe(destination)
      throw new Error('shortcut failed')
    })

    await expect(flipForkPointers(root, stage, 'win32', destination, io, writeShortcut)).rejects.toThrow(
      'shortcut failed'
    )
    expect(writeShortcut).toHaveBeenCalledOnce()
    expect(path.resolve(root, await fs.readlink(current))).toBe(path.join(releases, 'build-original'))
    expect(path.resolve(root, await fs.readlink(previous))).toBe(path.join(releases, 'build-older'))
  })

  it('logs an offline check quietly and reports failure of an explicit install', async () => {
    const { release } = forkReleaseFixture(root, 'https://example.invalid')
    const offline = new Error('offline')
    const log = vi.fn()
    const publish = vi.fn()
    let online = false
    const updater = new ForkUpdater({
      platform: 'linux',
      root,
      home: root,
      resources: path.join(root, 'absent'),
      argv: [],
      feed: 'https://example.invalid/feed',
      fetch: async url => {
        if (!online) {throw offline}
        return String(url).endsWith('/feed') ? Response.json(release) : new Response('bad archive')
      },
      publish,
      log,
      restartBlocked: () => false,
      restart: vi.fn()
    })
    await updater.check()
    expect(publish.mock.calls.map(([status]) => status.phase)).toEqual(['checking', 'idle'])
    expect(log).toHaveBeenCalledWith(offline)

    online = true
    await updater.check()
    expect(updater.status()).toEqual({ phase: 'available', buildId: release.buildId })
    await updater.act()
    expect(updater.status()).toMatchObject({ phase: 'error' })
    await updater.check()
    expect(updater.status()).toMatchObject({ phase: 'error' })
  })

  it('keeps lasting launch switches, strips one-shot arguments and defers an owned-backend restart', async () => {
    const home = path.join(root, 'home')
    const argv = [
      '/old/Hermes',
      '--sidebar-connection',
      'noah-littleobelisk-com',
      '--profile=Some Profile',
      '--no-sandbox',
      '--ozone-platform',
      'x11',
      'hermes://session/one-shot',
      'positional-file',
      '--hermes-bundle-swap-relaunched',
      '--hermes-sandbox-probe',
      '--new-session',
      '--remote-debugging-port=9222',
      '--inspect-brk',
      '--user-data-dir',
      'temporary-profile',
      '--',
      '--positional-switch'
    ]
    const args = [
      '--sidebar-connection=noah-littleobelisk-com',
      '--profile=Some Profile',
      '--no-sandbox',
      '--ozone-platform=x11'
    ]
    expect(forkRestartTarget('linux', home, root, argv, () => true)).toEqual({
      execPath: path.join(home, '.local/bin/hermes-desktop-launch'),
      args
    })
    expect(forkRestartTarget('win32', home, root, argv, () => true)).toEqual({
      execPath: path.join(current, 'Hermes.exe'),
      args
    })

    const { app, bytes, release } = forkReleaseFixture(root, 'https://example.invalid')
    const restart = vi.fn()
    let busy = true
    const updater = new ForkUpdater({
      platform: 'linux',
      home,
      root,
      argv,
      resources: path.join(app, '../absent'),
      feed: 'https://example.invalid/feed',
      fetch: async url => (String(url).endsWith('/feed') ? Response.json(release) : new Response(bytes)),
      publish: vi.fn(),
      restartBlocked: () => busy,
      restart
    })
    await updater.check()
    await updater.act()
    await updater.resumeRestart()
    expect(restart).not.toHaveBeenCalled()
    await updater.act()
    expect(updater.status()).toEqual({ phase: 'ready_to_restart', buildId: release.buildId, waiting: true })
    expect(restart).not.toHaveBeenCalled()
    busy = false
    await updater.resumeRestart()
    expect(restart).toHaveBeenCalledOnce()
    expect(restart).toHaveBeenCalledWith({ execPath: path.join(current, 'Hermes'), args })
  })
})

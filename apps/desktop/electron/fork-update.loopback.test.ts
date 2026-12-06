import * as fs from 'node:fs/promises'
import { createServer } from 'node:http'
import os from 'node:os'
import path from 'node:path'

import { expect, it, vi } from 'vitest'

import { forkReleaseFixture } from './fork-release-fixture'
import { ForkUpdater, type ForkUpdateStatus } from './fork-update'

// Run on Linux with HERMES_FORK_UPDATE_LOOPBACK=1 and permission to bind localhost.
it.runIf(process.env.HERMES_FORK_UPDATE_LOOPBACK === '1' && process.platform === 'linux')(
  'downloads a release over loopback and leaves current intact on corrupt bytes',
  async () => {
    const root = await fs.mkdtemp(path.join(os.tmpdir(), 'fork-loopback-'))
    const resources = path.join(root, 'original', 'resources')
    const launchRoot = path.join(root, 'install')
    const original = path.join(launchRoot, 'releases', 'build-original')
    const server = createServer()
    try {
      await new Promise<void>((resolve, reject) => server.once('error', reject).listen(0, '127.0.0.1', resolve))
      const address = server.address()
      if (!address || typeof address === 'string') {throw new Error('Expected TCP address')}
      const base = `http://127.0.0.1:${address.port}`
      const good = forkReleaseFixture(root, base)
      const bad = forkReleaseFixture(root, base, 'b'.repeat(40), '0401')
      const corrupt = bad.bytes.slice()
      corrupt[0] ^= 1
      let fixture = good
      server.on('request', (req, res) => {
        if (req.url === '/latest.json') {res.end(JSON.stringify(fixture.release))}
        else {res.end(fixture === good ? good.bytes : corrupt)}
      })

      const published: ForkUpdateStatus[] = []
      const updater = (runningResources: string) =>
        new ForkUpdater({
          platform: 'linux',
          home: root,
          root: launchRoot,
          resources: runningResources,
          argv: [],
          feed: `${base}/latest.json`,
          publish: state => published.push(state),
          restartBlocked: () => false,
          restart: vi.fn()
        })
      await fs.mkdir(original, { recursive: true })
      await fs.symlink(original, path.join(launchRoot, 'current'))
      const first = updater(resources)
      await first.check()
      expect(first.status()).toEqual({ phase: 'available', buildId: good.release.buildId })
      await first.act()
      expect(published.some(state => state.phase === 'downloading' && state.progress === 100)).toBe(true)
      expect(first.status()).toEqual({ phase: 'ready_to_restart', buildId: good.release.buildId, waiting: false })
      const current = path.join(launchRoot, 'current')
      const installed = await fs.realpath(current)
      expect(installed).toBe(path.join(launchRoot, 'releases', good.release.buildId))
      expect(await fs.realpath(path.join(launchRoot, 'previous'))).toBe(original)

      fixture = bad
      const second = updater(path.join(installed, 'resources'))
      await second.check()
      expect(second.status()).toEqual({ phase: 'available', buildId: bad.release.buildId })
      await second.act()
      expect(second.status().phase).toBe('error')
      expect(await fs.realpath(current)).toBe(installed)
      expect(await fs.realpath(path.join(launchRoot, 'previous'))).toBe(original)
      expect((await fs.readdir(path.join(launchRoot, 'releases'))).sort()).toEqual([
        good.release.buildId,
        'build-original'
      ])
    } finally {
      server.closeAllConnections()
      await new Promise<void>(resolve => server.close(() => resolve()))
      await fs.rm(root, { force: true, recursive: true })
    }
  }
)

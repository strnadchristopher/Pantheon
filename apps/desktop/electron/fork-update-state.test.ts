import assert from 'node:assert/strict'
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { test } from 'vitest'

import { ForkUpdatePhase, type ForkUpdateStatus, transitionForkUpdate } from './fork-update-state'
import { ForkUpdater } from './fork-update'

test('fork updates can refresh, stage, retry, and report progress in place', () => {
  const { Idle, Checking, Available, Downloading, Ready, Error: Failed } = ForkUpdatePhase
  const statuses: Record<ForkUpdateStatus['phase'], ForkUpdateStatus> = {
    [Idle]: { phase: Idle },
    [Checking]: { phase: Checking },
    [Available]: { phase: Available, buildId: 'fixture' },
    [Downloading]: { phase: Downloading, buildId: 'fixture', progress: 50 },
    [Ready]: { phase: Ready, buildId: 'fixture', waiting: true },
    [Failed]: { phase: Failed, buildId: 'fixture', error: 'fixture failure' }
  }
  const legal: Record<ForkUpdateStatus['phase'], readonly ForkUpdateStatus['phase'][]> = {
    [Idle]: [Checking, Idle],
    [Checking]: [Idle, Available, Ready],
    [Available]: [Checking, Downloading, Idle],
    [Downloading]: [Downloading, Ready, Failed],
    [Ready]: [Ready, Failed, Idle],
    [Failed]: [Downloading, Ready, Failed]
  }
  for (const current of Object.values(ForkUpdatePhase)) {
    for (const target of Object.values(ForkUpdatePhase)) {
      if (legal[current].includes(target)) {
        assert.equal(transitionForkUpdate(statuses[current], statuses[target]), statuses[target])
      } else {
        assert.throws(() => transitionForkUpdate(statuses[current], statuses[target]), new RegExp(`${current} -> ${target}`))
      }
    }
  }
})

test('a staged build waits for restart blockers and invokes restart once when cleared', async () => {
  const root = await mkdtemp(path.join(tmpdir(), 'fork-update-transition-'))
  try {
    const resources = path.join(root, 'current', 'resources')
    const commit = 'a'.repeat(40)
    const buildId = '20261207.0400-aaaaaaa'
    await mkdir(resources, { recursive: true })
    await writeFile(path.join(resources, 'fork-build.json'), JSON.stringify({ buildId, commit, builtAt: '2026-12-07T04:00:00Z' }))
    await writeFile(path.join(root, 'current', 'Hermes.exe'), '')
    let blocked = true
    const restarts: string[] = []
    const updater = new ForkUpdater({
      platform: 'win32',
      home: root,
      root,
      resources: path.join(root, 'running'),
      argv: ['Hermes.exe'],
      fetch: async () => { throw new Error('staged build should skip the feed') },
      publish() {},
      restartBlocked: () => blocked,
      restart: ({ execPath }) => restarts.push(execPath)
    })
    await updater.check()
    assert.deepEqual(updater.status(), { phase: 'ready_to_restart', buildId, waiting: false })
    await updater.act()
    assert.deepEqual(updater.status(), { phase: 'ready_to_restart', buildId, waiting: true })
    assert.deepEqual(restarts, [])
    blocked = false
    await updater.resumeRestart()
    await updater.act()
    assert.deepEqual(restarts, [path.join(root, 'current', 'Hermes.exe')])
  } finally {
    await rm(root, { recursive: true, force: true })
  }
})

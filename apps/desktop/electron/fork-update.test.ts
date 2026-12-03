import { mkdtemp, mkdir, writeFile, chmod, rm } from 'node:fs/promises'
import path from 'node:path'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { ForkUpdater } from './fork-update'

const roots: string[] = []
afterEach(async () => { await Promise.all(roots.splice(0).map(root => rm(root, { recursive: true, force: true }))) })
async function fixture() {
  const home = await mkdtemp(path.join(process.cwd(), '.cache-fork-update-'))
  roots.push(home)
  const quit = vi.fn()
  const launch = vi.fn(async () => {})
  const publish = vi.fn()
  const updater = new ForkUpdater({ home, platform: 'linux', pid: 123, quit, launch, publish })
  await mkdir(path.dirname(updater.script), { recursive: true })
  await mkdir(updater.directory, { recursive: true })
  await writeFile(updater.script, '#!/bin/sh\nexit 0\n')
  await chmod(updater.script, 0o700)
  const status = (s: unknown) => writeFile(path.join(updater.directory, 'status.json'), JSON.stringify(s))
  return { updater, status, quit, launch, publish }
}
describe('fork frontend updater', () => {
  it('hands off once and quits only for this run after verified installation', async () => {
    const { updater, status, quit, launch, publish } = await fixture()
    const run = await updater.start()
    expect((await updater.start()).runId).toBe(run.runId)
    expect(launch).toHaveBeenCalledOnce()
    expect(launch.mock.calls[0]).toEqual([updater.script, ['--run-id', run.runId, '--wait-pid', '123']])
    await status({ ...run, runId: 'old-run', phase: 'ready_to_restart' })
    await updater.poll()
    expect(quit).not.toHaveBeenCalled()
    await status({ ...run, phase: 'pack', progress: 65 })
    await updater.poll()
    expect(publish).toHaveBeenLastCalledWith(expect.objectContaining({ phase: 'pack' }))
    await status({ ...run, phase: 'ready_to_restart', progress: 98 })
    await updater.poll()
    expect(quit).toHaveBeenCalledOnce()
    updater.close()
  })
  it('keeps the app alive on failure and fences the Open log path', async () => {
    const { updater, status, quit } = await fixture()
    const run = await updater.start()
    await status({ ...run, phase: 'error', error: 'pack failed', log: '/etc/passwd' })
    await updater.poll()
    expect(quit).not.toHaveBeenCalled()
    expect(await updater.logPath()).toBeNull()
    const log = path.join(updater.directory, 'logs/update-test.log')
    await status({ ...run, phase: 'error', log })
    expect(await updater.logPath()).toBe(log)
    updater.close()
  })
})

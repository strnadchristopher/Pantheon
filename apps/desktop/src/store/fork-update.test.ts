import { afterEach, describe, expect, it, vi } from 'vitest'
import { $forkUpdate, startForkUpdate } from './fork-update'

afterEach(() => { vi.unstubAllGlobals(); $forkUpdate.set(null) })
describe('frontend update routing', () => {
  it('uses only the fork handoff when the Linux helper is present', async () => {
    const status = { runId: 'test', phase: 'fetch', progress: 5, error: null, log: '/log' }
    const start = vi.fn(async () => status)
    vi.stubGlobal('hermesDesktop', undefined)
    window.hermesDesktop = { forkUpdate: { available: async () => true, onStatus: () => () => {}, start } } as never
    expect(await startForkUpdate()).toBe(true)
    expect(start).toHaveBeenCalledOnce()
    expect($forkUpdate.get()).toEqual(status)
  })
  it('falls through on hosts without an executable helper', async () => {
    const start = vi.fn()
    window.hermesDesktop = { forkUpdate: { available: async () => false, start } } as never
    expect(await startForkUpdate()).toBe(false)
    expect(start).not.toHaveBeenCalled()
  })
})

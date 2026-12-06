import { expect, it, vi } from 'vitest'

import { forkUpdateAction } from '@/components/fork-update-status'
import { forkCopy } from '@/i18n/fork-copy'

import { applyUpdates, checkUpdates } from './updates'

it('only shows actionable fork update states and preserves progress and restart copy', () => {
  const copy = forkCopy('en')
  expect(forkUpdateAction({ phase: 'idle' }, copy)).toBeNull()
  expect(forkUpdateAction({ phase: 'checking' }, copy)).toBeNull()
  expect(forkUpdateAction({ phase: 'available', buildId: 'fixture' }, copy)).toMatchObject({ label: 'Update available', busy: false })
  expect(forkUpdateAction({ phase: 'downloading', buildId: 'fixture', progress: 42 }, copy)).toMatchObject({
    label: 'Downloading… 42%',
    busy: true
  })
  expect(forkUpdateAction({ phase: 'ready_to_restart', buildId: 'fixture', waiting: false }, copy)?.label).toBe(
    'Restart to finish updating'
  )
  expect(forkUpdateAction({ phase: 'ready_to_restart', buildId: 'fixture', waiting: true }, copy)?.label).toBe(
    'Restarting after current reply…'
  )
  expect(forkUpdateAction({ phase: 'error', buildId: 'fixture', error: 'fixture' }, copy)).toMatchObject({
    label: 'Retry',
    error: 'Update failed.'
  })
})

it('routes client checks and actions away from the stock update bridge', async () => {
  const check = vi.fn(async () => {})
  const act = vi.fn(async () => {})
  const updates = { check: vi.fn(), apply: vi.fn() }
  vi.stubGlobal('hermesDesktop', { forkUpdate: { check, act }, updates })
  try {
    await checkUpdates()
    expect(check).not.toHaveBeenCalled()
    await checkUpdates({ force: true })
    await applyUpdates()
    expect(check).toHaveBeenCalledOnce()
    expect(act).toHaveBeenCalledOnce()
    expect(updates.check).not.toHaveBeenCalled()
    expect(updates.apply).not.toHaveBeenCalled()
  } finally {
    vi.unstubAllGlobals()
  }
})

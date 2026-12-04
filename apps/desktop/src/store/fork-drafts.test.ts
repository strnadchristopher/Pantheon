import { afterEach, expect, it, vi } from 'vitest'

import type { ForkDraftRecord } from '../../electron/fork-draft-record'

afterEach(() => {
  vi.unstubAllGlobals()
  localStorage.clear()
  vi.resetModules()
})

it('lists a fresh draft on typing, restores it after reload, adopts it on send and removes it when cleared', async () => {
  const files = new Map<string, ForkDraftRecord>()
  let stamp = Date.now()
  vi.stubGlobal('hermesDesktop', {
    forkDrafts: {
      snapshot: () => [...files.values()],
      write: (input: ForkDraftRecord) => {
        const entry = { ...input, at: ++stamp }
        files.set(entry.key, entry)
        return entry
      },
      onChanged: () => () => undefined
    }
  })

  let drafts = await import('./fork-drafts')
  let composer = await import('./composer')
  const fresh = composer.rotateFreshDraftKey()
  drafts.rememberForkDraftOwner(fresh, { kind: 'fresh', profile: 'default' })
  composer.persistNativeComposerText(fresh, 'First line\nsecond line')
  expect(drafts.$forkDraftRows.get()).toMatchObject([{ id: fresh, title: 'First line' }])
  const empty = composer.rotateFreshDraftKey()
  expect(composer.takeSessionDraft(empty).text).toBe('')
  localStorage.clear()
  vi.resetModules()
  drafts = await import('./fork-drafts')
  composer = await import('./composer')
  composer.rotateFreshDraftKey(fresh)
  expect(composer.takeSessionDraft(null).text).toBe('First line\nsecond line')

  composer.announceNewSessionDraftKey('stored-id')
  expect(composer.adoptNewSessionDraft('stored-id')).toBe(true)
  expect(composer.takeSessionDraft('stored-id').text).toBe('First line\nsecond line')
  expect(drafts.$forkDraftRows.get()).toEqual([])
  expect(['stored-id', ...drafts.$forkDraftRows.get().map(row => row.id)]).toEqual(['stored-id'])

  const cleared = composer.rotateFreshDraftKey()
  drafts.rememberForkDraftOwner(cleared, { kind: 'fresh' })
  composer.persistNativeComposerText(cleared, 'Clear this')
  expect(drafts.$forkDraftRows.get()).toMatchObject([{ id: cleared }])
  composer.persistNativeComposerText(cleared, '')
  expect(drafts.$forkDraftRows.get()).toEqual([])
})

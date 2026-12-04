import { mkdtempSync, rmSync } from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { expect, it } from 'vitest'

import { ForkDraftStore } from './fork-draft-store'

it('restores the latest acknowledged draft after a store reload and keeps clears over stale legacy imports', () => {
  const directory = mkdtempSync(path.join(os.tmpdir(), 'hermes-drafts-'))
  try {
    const store = new ForkDraftStore(directory)
    const key = '__new__:draft'
    store.write({ key, text: 'a', owner: { kind: 'fresh', connectionId: 'noah', profile: 'writer' } })
    store.write({ key, text: 'a draft\nsecond line' })
    store.write({ key: 'existing-session', text: 'future reply' })
    const reopened = new ForkDraftStore(directory)
    expect(reopened.snapshot()).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          key,
          text: 'a draft\nsecond line',
          owner: { kind: 'fresh', connectionId: 'noah', profile: 'writer' }
        }),
        expect.objectContaining({ key: 'existing-session', text: 'future reply' })
      ])
    )
    reopened.write({ key, text: null })
    const restarted = new ForkDraftStore(directory)
    expect(restarted.write({ key, text: 'old renderer mirror', legacyAt: Date.now() }).text).toBeNull()
  } finally {
    rmSync(directory, { force: true, recursive: true })
  }
})

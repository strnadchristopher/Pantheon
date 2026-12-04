import { createHash } from 'node:crypto'
import {
  closeSync,
  fsyncSync,
  mkdirSync,
  openSync,
  readdirSync,
  readFileSync,
  renameSync,
  writeFileSync
} from 'node:fs'
import path from 'node:path'

import type { ForkDraftOwner, ForkDraftRecord } from './fork-draft-record'

const draftFile = (key: string) => `${createHash('sha256').update(key).digest('hex')}.json`

export class ForkDraftStore {
  private readonly records = new Map<string, ForkDraftRecord>()
  private stamp = 0

  constructor(private readonly directory: string) {
    mkdirSync(directory, { mode: 0o700, recursive: true })
    for (const name of readdirSync(directory)) {
      if (!/^[a-f0-9]{64}\.json$/.test(name)) continue
      const entry: ForkDraftRecord = JSON.parse(readFileSync(path.join(directory, name), 'utf8'))
      this.records.set(entry.key, entry)
      this.stamp = Math.max(this.stamp, entry.at)
    }
  }

  snapshot(): ForkDraftRecord[] {
    return [...this.records.values()]
  }

  write(input: { key: string; text: string | null; owner?: ForkDraftOwner; legacyAt?: number }): ForkDraftRecord {
    const { key, text, legacyAt } = input
    const current = this.records.get(key)
    // Seed each key once from Chromium. From then on the main process owns its ordering,
    // including cleared entries, so an old renderer mirror cannot resurrect a sent draft.
    if (current && (legacyAt !== undefined || (current.text === text && !input.owner))) return current
    const owner = input.owner ?? current?.owner
    if (current && current.text === text && JSON.stringify(owner) === JSON.stringify(current.owner)) return current
    const entry: ForkDraftRecord = { key, at: Math.max(Date.now(), this.stamp + 1, legacyAt ?? 0), text, owner }
    const file = path.join(this.directory, draftFile(key))
    const temp = `${file}.tmp`
    const fd = openSync(temp, 'w', 0o600)
    try {
      writeFileSync(fd, JSON.stringify(entry))
      fsyncSync(fd)
    } finally {
      closeSync(fd)
    }
    renameSync(temp, file)
    this.records.set(key, entry)
    this.stamp = entry.at
    return entry
  }
}

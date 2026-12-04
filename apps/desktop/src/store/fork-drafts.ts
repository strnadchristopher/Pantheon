import { atom } from 'nanostores'

import type { ForkDraftOwner, ForkDraftRecord } from '../../electron/fork-draft-record'

const bridge = () => (typeof window === 'undefined' ? undefined : window.hermesDesktop?.forkDrafts)

export const hasNativeDrafts = () => Boolean(bridge())

const records = new Map<string, ForkDraftRecord>((bridge()?.snapshot() ?? []).map(entry => [entry.key, entry]))
const NATIVE_OUTGOING_PREFIX = 'hermes:composer-outbox:'
export const nativeOutgoingKey = (id: string) => NATIVE_OUTGOING_PREFIX + id
export const isNativeOutgoingKey = (key: string) => key.startsWith(NATIVE_OUTGOING_PREFIX)

const pendingOwners = new Map<string, ForkDraftOwner>()

function listTitle(text: string): string {
  return (text.split(/\r?\n/, 1)[0] ?? '').trim()
}

export interface ForkDraftRow {
  id: string
  owner: ForkDraftOwner
  title: string
}

export function forkDraftRows(entries: Iterable<ForkDraftRecord>, listedIds: ReadonlySet<string>): ForkDraftRow[] {
  return [...entries]
    .sort((a, b) => b.at - a.at)
    .flatMap(({ key, text, owner }) =>
      owner && text?.trim() && !listedIds.has(key) ? [{ id: key, owner, title: listTitle(text) }] : []
    )
}

export const $forkDraftRows = atom(forkDraftRows(records.values(), new Set()))

function mergeRecord(entry: ForkDraftRecord) {
  const former = records.get(entry.key)
  if (former && former.at >= entry.at) return
  records.set(entry.key, entry)
  if (former?.owner || entry.owner) {
    const rows = forkDraftRows(records.values(), new Set())
    const current = $forkDraftRows.get()
    // Repainting the sidebar is only necessary for a title or membership change.
    if (
      rows.length !== current.length ||
      rows.some(
        (row, index) =>
          row.id !== current[index]?.id ||
          row.title !== current[index]?.title ||
          JSON.stringify(row.owner) !== JSON.stringify(current[index]?.owner)
      )
    )
      $forkDraftRows.set(rows)
  }
}

bridge()?.onChanged(mergeRecord)

export function rememberForkDraftOwner(key: string, owner: ForkDraftOwner) {
  if (hasNativeDrafts() && !records.get(key)?.owner) pendingOwners.set(key, owner)
}

export function listedForkDraft(key: string): ForkDraftOwner | undefined {
  const record = records.get(key)
  return record?.text?.trim() ? record.owner : undefined
}

export function forkDraftOwner(key: string): ForkDraftOwner | undefined {
  return records.get(key)?.owner ?? pendingOwners.get(key)
}

export function nativeDraftRecords() {
  return records.values()
}

export function writeForkDraft(key: string, text: string | null, legacyAt?: number): ForkDraftRecord | undefined {
  const known = records.get(key)
  const owner = pendingOwners.get(key) ?? known?.owner
  if (known && (legacyAt !== undefined || (known.text === text && owner === known.owner))) return known

  const entry = bridge()?.write({ key, text, owner, legacyAt })
  if (entry) {
    mergeRecord(entry)
    pendingOwners.delete(key)
    return entry
  }
}

export function onNativeDraftChanged(handler: (entry: ForkDraftRecord) => void) {
  bridge()?.onChanged(handler)
}

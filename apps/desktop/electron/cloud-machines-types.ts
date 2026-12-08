/** Persistent machine links shared with the gateway registry writer. */

/** The server-owned machine link a saved row carries once the gateway's sync names it. */
export interface CloudMachineLink {
  accountId: string
  machineId: string
}

/** Normalize and deduplicate per-machine disconnect suppression entries. */
export function normalizeDisconnectedCloudMachines(raw: unknown): CloudMachineLink[] {
  if (!Array.isArray(raw)) {
    return []
  }

  const seen = new Set<string>()
  const out: CloudMachineLink[] = []

  for (const item of raw) {
    if (!item || typeof item !== 'object' || Array.isArray(item)) {
      continue
    }

    const row = item as Record<string, unknown>

    if (typeof row.accountId !== 'string' || typeof row.machineId !== 'string') {
      continue
    }

    const accountId = row.accountId.trim()
    const machineId = row.machineId.trim()
    const key = `${accountId}\0${machineId}`

    if (!accountId || !machineId || seen.has(key)) {
      continue
    }

    seen.add(key)
    out.push({ accountId, machineId })
  }

  return out
}

/** Registry field spread for `disconnectedCloudMachines`, omitted when empty. */
export function disconnectedCloudMachinesField(raw: unknown): { disconnectedCloudMachines?: CloudMachineLink[] } {
  const entries = normalizeDisconnectedCloudMachines(raw)

  return entries.length > 0 ? { disconnectedCloudMachines: entries } : {}
}

/**
 * THE identity for "is this saved row a Hermes Cloud machine": its `cloudAccountId` +
 * `cloudMachineId`, whatever its `kind`. A hand-saved `remote` row the sync adopted keeps its kind,
 * label and sign-in, and is still dialled with the machine pass and never woken by background polls.
 */
export function cloudMachineLink(
  row: null | undefined | { cloudAccountId?: unknown; cloudMachineId?: unknown }
): CloudMachineLink | null {
  const accountId = typeof row?.cloudAccountId === 'string' ? row.cloudAccountId.trim() : ''
  const machineId = typeof row?.cloudMachineId === 'string' ? row.cloudMachineId.trim() : ''

  return accountId && machineId ? { accountId, machineId } : null
}


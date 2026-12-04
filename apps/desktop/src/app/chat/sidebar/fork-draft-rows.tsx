import { useStore } from '@nanostores/react'
import { useMemo } from 'react'

import { SidebarMenu, SidebarMenuButton, SidebarMenuItem } from '@/components/ui/sidebar'
import { useI18n } from '@/i18n'
import { forkCopy } from '@/i18n/fork-copy'
import { FileText } from '@/lib/icons'
import { $freshDraftKey } from '@/store/composer'
import { $forkDraftRows, forkDraftOwner } from '@/store/fork-drafts'
import { $sessionListProfileScope, ALL_PROFILES } from '@/store/profile'
import { $connection, $selectedStoredSessionId, $sessions } from '@/store/session'
import { $focusedStoredSessionId } from '@/store/session-focus'
import type { SessionInfo } from '@/types/hermes'

/** A by-id probe can find a gateway-reserved tile before its first message. */
export function visibleForkSessionRows(rows: SessionInfo[]): SessionInfo[] {
  const isEmptyDraftTile = (row: SessionInfo) =>
    !row.message_count && !row.preview && forkDraftOwner(row.id)?.kind === 'tile'
  return rows.some(isEmptyDraftTile) ? rows.filter(row => !isEmptyDraftTile(row)) : rows
}

export function useForkDraftRows(query: string) {
  const drafts = useStore($forkDraftRows)
  const sessions = useStore($sessions)
  const connectionId = useStore($connection)?.connectionId
  const profile = useStore($sessionListProfileScope)
  return useMemo(() => {
    const listed = new Set(visibleForkSessionRows(sessions).flatMap(row => [row.id, row._lineage_root_id]))
    const filter = query.trim().toLowerCase()
    return drafts.filter(
      ({ id, owner, title }) =>
        !listed.has(id) &&
        (profile === ALL_PROFILES || !owner.connectionId || owner.connectionId === connectionId) &&
        (profile === ALL_PROFILES || !owner.profile || profile === owner.profile) &&
        (!filter || title.toLowerCase().includes(filter))
    )
  }, [connectionId, drafts, profile, query, sessions])
}

export function ForkDraftRows({
  rows,
  open
}: {
  rows: ReturnType<typeof useForkDraftRows>
  open: (id: string) => void
}) {
  const { locale } = useI18n()
  const selected = useStore($selectedStoredSessionId)
  const focused = useStore($focusedStoredSessionId)
  const fresh = useStore($freshDraftKey)
  if (!rows.length) return null
  return (
    <SidebarMenu className="max-h-40 shrink-0 overflow-y-auto">
      {rows.map(row => (
        <SidebarMenuItem key={row.id}>
          <SidebarMenuButton
            data-slot="row-button"
            isActive={row.id === (focused || selected || fresh)}
            onClick={() => open(row.id)}
          >
            <FileText className="size-4 shrink-0" />
            <span className="truncate">{row.title || forkCopy(locale).draft}</span>
          </SidebarMenuButton>
        </SidebarMenuItem>
      ))}
    </SidebarMenu>
  )
}

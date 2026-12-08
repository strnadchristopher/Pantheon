import { useChatOwner } from '@/app/chat/use-chat-owner'
import type { HermesGateway } from '@/hermes'
import { activeGatewayRoute } from '@/store/gateway'

import { UpdatesBriefing } from './briefing'
import { decideUpdate, type UpdatesOwner, useUpdates, useUpdatesSession } from './use-updates'

type Ask = (message: string) => Promise<boolean> | boolean

export function useUpdatesTranscript(sessionId: string | null, gateway: HermesGateway | null, onAsk?: Ask) {
  const chat = useChatOwner(sessionId)
  const owner = chat.profile ? { profile: chat.profile, connectionId: chat.connectionId ?? null } : activeGatewayRoute()
  const opened = useUpdatesSession(owner, chat.row?._lineage_root_id ?? sessionId)

  if (!onAsk || !sessionId || (!opened && chat.row?.source !== 'updates')) {
    return undefined
  }

  return <UpdatesTranscript gateway={gateway} onAsk={onAsk} owner={owner} />
}

function UpdatesTranscript({ owner, gateway, onAsk }: {
  owner: UpdatesOwner
  gateway: HermesGateway | null
  onAsk: Ask
}) {
  const updates = useUpdates(owner, gateway)

  return (
    <UpdatesBriefing briefing={updates.briefing} onAsk={group => onAsk(`Tell me about upstream group ${group} and what it would change in Pantheon.`)}
      onDecide={params => decideUpdate(owner, params)}
      unavailable={Boolean(updates.error)} />
  )
}

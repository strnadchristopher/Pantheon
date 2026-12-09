import { useStore } from '@nanostores/react'
import { useMemo } from 'react'

import { Button } from '@/components/ui/button'
import { useI18n } from '@/i18n'
import { useSessionSlice } from '@/lib/use-session-slice'
import { $offlineDelivery, $queuedPromptsBySession, cancelOfflinePrompt } from '@/store/composer-queue'

export function useOfflinePrompts(sessionKey: string | null, routeMismatch: boolean, gatewayOpen: boolean) {
  const rows = useMemo(() => sessionKey && !routeMismatch
    ? <OfflinePromptRows sessionKey={sessionKey} />
    : null, [sessionKey, routeMismatch])

  return { rows, disconnected: !gatewayOpen && !routeMismatch }
}

export function OfflinePromptRows({ sessionKey }: { sessionKey: string }) {
  const { t } = useI18n()
  const queue = useSessionSlice($queuedPromptsBySession, sessionKey)
  const delivery = useStore($offlineDelivery)

  return queue
    .filter(entry => entry.offline)
    .map(entry => {
      const state = delivery[entry.id] ?? 'queued'
      if (state === 'sent') {
        return null
      }
      return (
        <div className="mb-3 flex self-end flex-col items-end gap-1" data-slot="offline-prompt" key={entry.id}>
          <div className="max-w-full rounded-xl bg-muted px-3 py-2 break-words whitespace-pre-wrap">
            {entry.displayText || entry.text || entry.attachments.map(attachment => attachment.label).join(', ')}
          </div>
          <div className="flex items-center gap-2 text-xs text-muted-foreground">
            <span role="status">{t.activity[state]}</span>
            {state !== 'sending' && (
              <Button onClick={() => void cancelOfflinePrompt(sessionKey, entry.id)} size="xs" variant="ghost">
                {t.common.cancel}
              </Button>
            )}
          </div>
        </div>
      )
    })
}

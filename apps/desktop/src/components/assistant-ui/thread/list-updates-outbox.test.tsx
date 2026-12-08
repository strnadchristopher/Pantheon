import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'

import { OfflinePromptRows } from '@/app/chat/offline-prompt-rows'
import { refreshUpdates } from '@/app/updates/use-updates'
import { $offlineDelivery, $queuedPromptsBySession, enqueueQueuedPrompt } from '@/store/composer-queue'
import { activeGatewayRoute, requestGatewayForAgent } from '@/store/gateway'
import { $sessions } from '@/store/session'

import { assistantMessage, stubThreadEnvironment, stubThreadViewportSize, ThreadRuntime } from '../test-utils'

import { Thread } from '.'

vi.mock(import('@/store/gateway'), async importOriginal => ({
  ...await importOriginal(),
  requestGatewayForAgent: vi.fn()
}))

stubThreadEnvironment()
stubThreadViewportSize()

afterEach(() => {
  cleanup()
  $sessions.set([])
  $queuedPromptsBySession.set({})
  $offlineDelivery.set({})
  vi.clearAllMocks()
})

it('keeps Updates cards and cancellable offline prompts around the same chat transcript', async () => {
  const sessionId = 'updates-with-outbox'
  $sessions.set([{ id: sessionId, source: 'updates', message_count: 1, title: 'Updates' } as never])
  vi.mocked(requestGatewayForAgent).mockResolvedValue({
    count: 1,
    groups: [{
      category: 'recommended', conflict: false, files: ['providers.py'], id: 'provider-recovery',
      pantheon_commit: null, reason: '', state: 'recommended', title: 'Recover a provider',
      why: 'Recovers a crashed provider.'
    }],
    scanned_at: null
  })
  await refreshUpdates(activeGatewayRoute())
  enqueueQueuedPrompt(sessionId, { attachments: [], offline: true, text: 'Explain this update when reconnected' })

  const onAsk = vi.fn().mockReturnValue(true)

  const { container } = render(
    <ThreadRuntime messages={[assistantMessage()]}>
      <Thread onAskUpstream={onAsk} sessionId={sessionId} sessionKey={sessionId}
        transcriptTail={<OfflinePromptRows sessionKey={sessionId} />} />
    </ThreadRuntime>
  )

  const viewport = container.querySelector<HTMLElement>('[data-slot="aui_thread-viewport"]')!
  const cards = within(viewport).getByText('Recover a provider')
  const answer = await within(viewport).findByText('done')
  const queued = within(viewport).getByText('Explain this update when reconnected')
  expect(cards.compareDocumentPosition(answer) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  expect(answer.compareDocumentPosition(queued) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()

  fireEvent.click(within(viewport).getByRole('button', { name: 'Ask' }))
  expect(onAsk).toHaveBeenCalledWith('Tell me about upstream group provider-recovery and what it would change in Pantheon.')
  fireEvent.click(within(viewport).getByRole('button', { name: 'Cancel' }))
  expect(screen.queryByText('Explain this update when reconnected')).toBeNull()
  expect(screen.getByText('Recover a provider')).toBeTruthy()
  expect(screen.getByText('done')).toBeTruthy()
})

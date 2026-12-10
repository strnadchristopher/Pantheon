import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { renderHook } from '@testing-library/react'
import type { ReactNode } from 'react'
import { expect, it, vi } from 'vitest'

import { forkSubscriptionQueryKey } from '@/lib/fork-subscriptions'

import { useForkSubscriptionStatus } from './fork-subscription-status'

vi.mock('@/store/connections', async () => {
  const { atom } = await import('nanostores')

  return { $activeConnectionId: atom<string | null>('remote') }
})
vi.mock('@/store/profile', async () => {
  const { atom } = await import('nanostores')

  return { $activeGatewayProfile: atom('work') }
})
vi.mock('@/store/session', async () => {
  const { atom } = await import('nanostores')

  return { $gatewayState: atom('open') }
})
vi.mock('@/store/gateway', () => ({ requestGatewayForAgent: vi.fn() }))

const known = (remaining_pct: number) => ({ status: 'known' as const, remaining_pct })

it('lists Claude Max first and leaves out a window the provider does not have', () => {
  const client = new QueryClient()
  client.setQueryData(forkSubscriptionQueryKey('remote', 'work'), {
    enabled: true,
    ttl_s: 120,
    accounts: [
      { id: 'claude-max', label: 'Claude Max', five_hour: known(88), weekly: known(64), age_s: 3, observed_at: 1 },
      {
        id: 'openai',
        label: 'OpenAI',
        five_hour: { status: 'unsupported' as const },
        weekly: known(34),
        age_s: 3,
        observed_at: 1
      }
    ]
  })

  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  )

  const { result } = renderHook(() => useForkSubscriptionStatus(), { wrapper })
  const items = result.current.items.map(item => [item.label, item.detail, item.title])

  expect(items[0]?.slice(0, 2)).toEqual(['Claude Max', '88% / 64%'])
  expect(items[1]?.slice(0, 2)).toEqual(['OpenAI', '34%'])
  expect(items[1]?.[2]).toContain('weekly remaining')
  expect(items[1]?.[2]).not.toMatch(/5h|Unsupported/)
})

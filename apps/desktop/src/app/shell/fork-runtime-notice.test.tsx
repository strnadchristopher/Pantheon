import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import type { WritableAtom } from 'nanostores'
import { expect, it, vi } from 'vitest'

import { $activeConnectionId } from '@/store/connections'
import { requestGatewayForAgent } from '@/store/gateway'
import { $activeGatewayProfile } from '@/store/profile'
import { $gatewayState } from '@/store/session'

import { ForkRuntimeNotice } from './fork-runtime-notice'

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

it('shows a read-only update notice for the connected fork inference runtime', async () => {
  const request = vi.mocked(requestGatewayForAgent)
  const commit = 'a'.repeat(40)
  const running = 'b'.repeat(40)
  const build = '20261206.1200-aaaaaaaaaaaa'
  request.mockResolvedValueOnce({
    enabled: true, available: build, commit,
    running_commit: running, running_version: '0.23.0'
  }).mockResolvedValueOnce({ enabled: false })

  const client = new QueryClient()
  render(<QueryClientProvider client={client}><ForkRuntimeNotice /></QueryClientProvider>)
  const notice = await screen.findByText('Fork inference update available')
  expect(request).toHaveBeenCalledWith('remote', 'work', 'fork.runtime_update', { profile: 'work' }, 20_000, expect.any(AbortSignal))
  fireEvent.click(notice)
  expect(screen.getByTitle(running).textContent).toBe('Running 0.23.0 (bbbbbbbbbbbb)')
  expect(screen.getByTitle(commit).textContent).toContain(build)
  expect(screen.getByText('hermes fork-runtime check')).toBeTruthy()
  expect(request).toHaveBeenCalledTimes(1)

  const connection = $activeConnectionId as WritableAtom<string | null>
  act(() => {
    connection.set('other')
    $activeGatewayProfile.set('default')
  })
  expect(screen.queryByText('Fork inference update available')).toBeNull()
  await waitFor(() => expect(request).toHaveBeenCalledWith(
    'other', 'default', 'fork.runtime_update', { profile: 'default' }, 20_000, expect.any(AbortSignal)
  ))
  act(() => $gatewayState.set('closed'))
  expect(screen.queryByText('Fork inference update available')).toBeNull()
})

import type { UpstreamGroup, UpstreamStatus } from '@hermes/shared/gateway-canonical'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { afterEach, expect, it, vi } from 'vitest'

import { SimplifiedGlobalNav } from '@/app/chat/sidebar/simplified-global-nav'
import { RootTooltipProvider } from '@/components/ui/tooltip'
import type { HermesGateway } from '@/hermes'
import { $gateway, requestGatewayForAgent } from '@/store/gateway'

import { UpdatesBriefing } from './briefing'

vi.mock('@/store/gateway', async importOriginal => {
  const actual = await importOriginal<typeof import('@/store/gateway')>()

  return { ...actual, requestGatewayForAgent: vi.fn() }
})

const group: UpstreamGroup = {
  category: 'recommended',
  conflict: false,
  files: ['providers.py'],
  id: 'fixture-group',
  pantheon_commit: null,
  reason: '',
  state: 'recommended',
  title: 'fix: recover a provider',
  why: 'Recovers a crashed provider.'
}
const briefing: UpstreamStatus = { count: 1, groups: [group], scanned_at: null }

afterEach(() => {
  cleanup()
  $gateway.set(null)
  vi.clearAllMocks()
})

it('refreshes the Updates rail badge on gateway changes and hides zero', async () => {
  let deliverChange: (() => void) | undefined
  vi.mocked(requestGatewayForAgent).mockResolvedValueOnce(briefing).mockResolvedValueOnce({ ...briefing, count: 0 })
  $gateway.set({
    onState: (callback: (state: string) => void) => {
      callback('open')

      return vi.fn()
    },
    onEvent: (callback: (event: { type: string }) => void) => {
      deliverChange = () => callback({ type: 'upstream.changed' })

      return vi.fn()
    }
  } as unknown as HermesGateway)
  render(<MemoryRouter><RootTooltipProvider><SimplifiedGlobalNav onNavigate={vi.fn()} /></RootTooltipProvider></MemoryRouter>)

  const rail = screen.getByRole('button', { name: 'Updates' })
  expect(await within(rail).findByText('1')).toBeTruthy()
  expect(requestGatewayForAgent).toHaveBeenCalledWith(null, expect.any(String), 'upstream.status')
  await act(async () => deliverChange?.())
  expect(within(rail).queryByText('0')).toBeNull()
  expect(rail.querySelector('[data-slot="updates-badge"]')).toBeNull()
})

it('dispatches Take and Ask with the same group identity and shows a decided card in place', async () => {
  const onDecide = vi.fn().mockResolvedValue(undefined)
  const onAsk = vi.fn().mockReturnValue(true)
  const view = render(<UpdatesBriefing briefing={briefing} onAsk={onAsk} onDecide={onDecide} />)
  expect(screen.getByText('providers.py')).toBeTruthy()
  await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Ask' })))
  expect(onAsk).toHaveBeenCalledWith(group.id)
  await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Take' })))
  expect(onDecide).toHaveBeenCalledWith({ action: 'take', group: group.id })
  view.rerender(<UpdatesBriefing briefing={{ ...briefing, count: 0, groups: [{ ...group, state: 'taken' }] }}
    onAsk={onAsk} onDecide={onDecide} />)
  expect(screen.getByText('Taken')).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Take' })).toBeNull()
})

it('requires a skip reason and reports a failed decision without removing the card', async () => {
  const onDecide = vi.fn().mockRejectedValue(new Error('Could not save decision'))
  render(<UpdatesBriefing briefing={briefing} onAsk={vi.fn()} onDecide={onDecide} />)
  fireEvent.click(screen.getByRole('button', { name: 'Skip' }))
  const submit = screen.getAllByRole('button', { name: 'Skip' }).at(-1)!
  expect(submit.hasAttribute('disabled')).toBe(true)
  fireEvent.change(screen.getByRole('textbox', { name: 'Reason for skipping' }), { target: { value: 'Already addressed' } })
  fireEvent.click(submit)
  expect((await screen.findByRole('alert')).textContent).toBe('Could not save decision')
  expect(onDecide).toHaveBeenCalledWith({ action: 'skip', group: group.id, reason: 'Already addressed' })
  expect(screen.getByText(group.title)).toBeTruthy()
})

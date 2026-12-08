// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'

import { SettingsOwnerContext } from './profile-scope'
import { WritingStyleSettings } from './writing-style-settings'

const { request } = vi.hoisted(() => ({ request: vi.fn() }))

vi.mock('@/store/gateway', async importOriginal => ({
  ...(await importOriginal<typeof import('@/store/gateway')>()),
  requestGatewayForAgent: request
}))

afterEach(() => {
  cleanup()
  request.mockReset()
})

it('reads the owning profile, previews its rules, and persists the toggle across remounts', async () => {
  let enabled = true
  request.mockImplementation(async (_connection, _profile, method, params) => {
    if (method === 'config.set') {
      enabled = params.value
    }

    return { value: enabled, prompt: enabled ? '- Use natural contractions.' : '' }
  })

  const panel = (
    <SettingsOwnerContext.Provider value={{ connectionId: 'synthetic-server', profile: 'worker' }}>
      <WritingStyleSettings />
    </SettingsOwnerContext.Provider>
  )

  const mounted = render(panel)
  const toggle = screen.getByRole('switch', { name: 'Talk like me' })
  await screen.findByText('Use natural contractions.')
  expect(toggle.getAttribute('aria-checked')).toBe('true')

  fireEvent.click(toggle)
  await waitFor(() => expect(toggle.getAttribute('aria-checked')).toBe('false'))
  expect(screen.queryByText('Use natural contractions.')).toBeNull()
  expect(request).toHaveBeenCalledWith('synthetic-server', 'worker', 'config.set', {
    key: 'agent.talk_like_me',
    value: false
  })

  mounted.unmount()
  render(panel)
  const restored = screen.getByRole('switch', { name: 'Talk like me' })
  await waitFor(() => expect((restored as HTMLButtonElement).disabled).toBe(false))
  expect(restored.getAttribute('aria-checked')).toBe('false')
})

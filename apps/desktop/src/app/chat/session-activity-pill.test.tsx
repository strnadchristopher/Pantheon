import type { ConnectionState } from '@hermes/shared'
import { act, cleanup, render, screen } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'

import { SessionActivityPill, SUSTAINED_OUTAGE_MS } from './session-activity-pill'

afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

it('keeps the transcript during a disconnect and shows redial and sustained outage separately', () => {
  vi.useFakeTimers()
  const pane = (state: ConnectionState) => (
    <section>
      <p>Transcript stays on screen</p>
      <SessionActivityPill
        connectionState={state}
        gateway={null}
        routeMismatch={false}
        sessionId={null}
        storedSessionId="session"
      />
    </section>
  )

  const { rerender } = render(pane('open'))
  const transcript = screen.getByText('Transcript stays on screen')
  rerender(pane('closed'))
  expect(screen.getByText('Disconnected')).toBeTruthy()

  act(() => vi.advanceTimersByTime(3000))
  expect(screen.queryByText(/connection lost/i)).toBeNull()
  rerender(pane('connecting'))
  expect(screen.getByText('Reconnecting')).toBeTruthy()
  act(() => vi.advanceTimersByTime(SUSTAINED_OUTAGE_MS - 3000))
  expect(screen.getByText(/connection lost/i)).toBeTruthy()
  expect(screen.getByText('Transcript stays on screen')).toBe(transcript)

  rerender(pane('open'))
  expect(screen.queryByText(/connection lost/i)).toBeNull()
  expect(screen.getByText('Transcript stays on screen')).toBe(transcript)
})

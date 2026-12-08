import { describe, expect, it } from 'vitest'

import { HERMES_API_SESSION_SIGN_IN, SESSION_AUTH_BACKOFF_MS, SessionAuthBackoff, unwrapSessionSignIn } from './session-auth-backoff'

describe('session read authentication backoff', () => {
  it('pauses a gateway after the first refusal, with other gateways unaffected', () => {
    let now = 1
    const backoff = new SessionAuthBackoff(() => now)
    expect(backoff.record('first', 'Sign in')).toBe(true)
    expect(backoff.record('first', 'Duplicate failure')).toBe(false)
    expect(backoff.get('first')).toBe('Sign in')
    expect(backoff.get('second')).toBeUndefined()

    now += SESSION_AUTH_BACKOFF_MS
    expect(backoff.get('first')).toBeUndefined()
    expect(backoff.record('first', 'Sign in again')).toBe(true)
    backoff.clear('first')
    expect(backoff.get('first')).toBeUndefined()
  })

  it('lets only one session read retry after backoff expires', async () => {
    let now = 0
    const backoff = new SessionAuthBackoff(() => now)
    backoff.record('gateway', 'Sign in')
    now += SESSION_AUTH_BACKOFF_MS

    const release = await backoff.acquireRetry('gateway')
    expect(release).toBeTypeOf('function')
    const waiting = backoff.acquireRetry('gateway')
    backoff.record('gateway', 'Still signed out')
    release?.()

    expect(await waiting).toBeUndefined()
    expect(backoff.get('gateway')).toBe('Still signed out')
  })

  it('preserves the renderer rejection without rejecting the main process IPC handler', () => {
    expect(() => unwrapSessionSignIn({ [HERMES_API_SESSION_SIGN_IN]: 'Sign in' })).toThrow('Sign in')
    const response = { messages: [] }
    expect(unwrapSessionSignIn(response)).toBe(response)
  })
})

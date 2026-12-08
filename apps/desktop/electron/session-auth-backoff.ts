export const HERMES_API_SESSION_SIGN_IN = '__hermesSessionSignIn__'
export const SESSION_AUTH_BACKOFF_MS = 30_000

export class SessionAuthBackoff {
  private readonly refused = new Map<string, { until: number; message: string }>()
  private readonly retrying = new Map<string, Promise<void>>()

  constructor(private readonly now = Date.now) {}

  get(gateway: string): string | undefined {
    const refusal = this.refused.get(gateway)

    return refusal && refusal.until > this.now() ? refusal.message : undefined
  }

  async acquireRetry(gateway: string): Promise<(() => void) | undefined> {
    if (this.refused.has(gateway) && this.get(gateway) === undefined) {
      const pending = this.retrying.get(gateway)

      if (pending) {
        await pending
        return this.acquireRetry(gateway)
      }

      const { promise, resolve } = Promise.withResolvers<void>()
      this.retrying.set(gateway, promise)

      return () => {
        this.retrying.delete(gateway)
        resolve()
      }
    }
  }

  record(gateway: string, message: string): boolean {
    if (this.get(gateway) !== undefined) {
      return false
    }

    this.refused.set(gateway, { until: this.now() + SESSION_AUTH_BACKOFF_MS, message })

    return true
  }

  clear(gateway: string): void {
    this.refused.delete(gateway)
  }
}

export function unwrapSessionSignIn(value: unknown): unknown {
  if (value && typeof value === 'object' && Object.keys(value).length === 1 && HERMES_API_SESSION_SIGN_IN in value) {
    const message = value[HERMES_API_SESSION_SIGN_IN]

    if (typeof message === 'string') {
      throw new Error(message)
    }
  }

  return value
}

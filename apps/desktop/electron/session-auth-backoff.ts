export const HERMES_API_SESSION_SIGN_IN = '__hermesSessionSignIn__'
export const SESSION_AUTH_BACKOFF_MS = 30_000

export class SessionAuthBackoff {
  private readonly refused = new Map<string, { until: number; message: string }>()

  constructor(private readonly now = Date.now) {}

  get(gateway: string): string | undefined {
    const refusal = this.refused.get(gateway)
    if (!refusal) {return}
    if (refusal.until > this.now()) {return refusal.message}
    this.refused.delete(gateway)
  }

  record(gateway: string, message: string): boolean {
    if (this.get(gateway) !== undefined) {return false}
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
    if (typeof message === 'string') {throw new Error(message)}
  }
  return value
}

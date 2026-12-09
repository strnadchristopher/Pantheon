import { HERMES_API_EXPECTED_404 } from './api-expected-404'
import { readStatusCode } from './api-transport'
import { isReauthRequiredError } from './backend-health'
import { isNotFoundApiError } from './profile-session-routing'
import { HERMES_API_SESSION_SIGN_IN, type SessionAuthBackoff } from './session-auth-backoff'
import { redactSecrets } from './ssh-connection'

// Format an api-request failure for desktop.log. The renderer only ever sees
// the invoke rejection; the real stack lives here in main, so persist it
// before rethrowing. Clamp: paths and error detail must not bloat the log.
function formatApiRequestFailure(
  request: { method?: string; path?: string } | null | undefined,
  error: unknown
): string {
  const method = String(request?.method ?? 'GET').toUpperCase()
  const path = String(request?.path ?? '(no path)').slice(0, 500)
  const detail = error instanceof Error ? (error.stack ?? error.message) : String(error)

  return `[hermes:api ${method} ${path}] ${detail}`.slice(0, 6000)
}

export function isSessionRead(request: { method?: string; path?: string } | null | undefined): boolean {
  return (request?.method ?? 'GET').toUpperCase() === 'GET' && /^\/api\/sessions\/[^/?]+/.test(request?.path ?? '')
}

interface ApiRequestOptions {
  backoff: SessionAuthBackoff
  resolveOAuthGateway: () => string | null
  dispatch: () => Promise<unknown>
  mutating: boolean
  log: (message: string) => void
  flushLog: () => void
}

export async function runApiRequest(
  request: { method?: string; path?: string } | null | undefined,
  { backoff, resolveOAuthGateway, dispatch, mutating, log, flushLog }: ApiRequestOptions
): Promise<unknown> {
  let oauthGateway: string | null = null
  let releaseAuthProbe: (() => void) | undefined

  try {
    oauthGateway = resolveOAuthGateway()

    if (oauthGateway) {
      releaseAuthProbe = await backoff.acquireRetry(oauthGateway)
      const refused = backoff.get(oauthGateway)

      if (refused) {
        return { [HERMES_API_SESSION_SIGN_IN]: refused }
      }
    }

    const response = await dispatch()

    if (!mutating && oauthGateway && releaseAuthProbe) {
      backoff.clear(oauthGateway)
    }

    return response
  } catch (error) {
    if (oauthGateway && (isReauthRequiredError(error) || readStatusCode(error) === 401)) {
      const message = redactSecrets(error instanceof Error ? error.message : String(error))
      if (backoff.record(oauthGateway, message)) {
        log(`[hermes:api] ${new URL(oauthGateway).host} session reads paused: ${message.replace(/[\r\n]+/g, ' ').slice(0, 500)}`)
      }
      return { [HERMES_API_SESSION_SIGN_IN]: message }
    }

    if (oauthGateway && releaseAuthProbe) {
      backoff.clear(oauthGateway)
    }

    // Electron logs "Error occurred in handler for 'hermes:api'" with a full
    // stack for EVERY rejected invoke, and there is no opt-out on the handler.
    // Session resolution is a deliberate probe ladder (`resolveStoredSession`:
    // cache → active backend → each other profile) and the renderer already
    // handles a miss by falling to the next rung — so an expected 404 is not an
    // error condition. Left rejecting, it printed a multi-line stack per probe
    // on every startup and session switch: pure noise that buries genuine
    // handler failures.
    //
    // So don't reject for that one case — RESOLVE with a sentinel and let
    // preload (our own code, the other side of the same seam) turn it back into
    // a rejection with the identical `404: <body>` message. The renderer
    // contract is unchanged; only Electron's logging is bypassed. Every other
    // failure still rejects and still logs in full.
    if (isNotFoundApiError(error)) {
      return { [HERMES_API_EXPECTED_404]: String((error as any)?.message ?? error) }
    }

    // Persist the failure (full stack) before the rejection crosses to the
    // renderer, where the invoke wrapper strips it to a one-line message.
    log(formatApiRequestFailure(request, error))
    flushLog()

    throw error
  } finally {
    releaseAuthProbe?.()
  }
}

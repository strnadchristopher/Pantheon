import { cleanup, render } from '@testing-library/react'
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'

import { markSessionCreatedThisRun } from '@/app/session/hooks/use-session-actions/created-this-run'
import type * as HermesModule from '@/hermes'
import {
  $freshDraftKey,
  clearSessionDraft,
  createComposerAttachmentScope,
  mainComposerScope,
  requestComposerDraftSync,
  rotateFreshDraftKey,
  takeSessionDraft
} from '@/store/composer'
import { __runDeadSessionPrunePass, resetDeadSessionPrune } from '@/store/dead-session-prune'
import { $activeGatewayProfile, $profiles } from '@/store/profile'
import { $sessions } from '@/store/session'
import type { ProfileInfo } from '@/types/hermes'

import { markActiveComposer } from '../focus'
import { composerPlainText, renderComposerContents } from '../rich-editor'
import { ComposerScopeProvider, MAIN_COMPOSER_SCOPE } from '../scope'

import { useComposerDraft } from './use-composer-draft'

// Every by-id lookup 404s: a fresh `__new__:<uuid>` scope is no session at all,
// and a chat minted this run has no state.db row until its first turn persists.
const getSessionMock = vi.hoisted(() => vi.fn(async () => Promise.reject(new Error('404: {"detail":"Session not found"}'))))

vi.mock('@/hermes', async importOriginal => ({
  ...(await importOriginal<typeof HermesModule>()),
  getSession: getSessionMock
}))

vi.mock('@assistant-ui/react', () => ({
  useAui: () => ({ composer: () => ({ setText: vi.fn() }) }),
  useAuiState: (selector: (state: { composer: { text: string } }) => unknown) => selector({ composer: { text: '' } }),
  useComposerRuntime: () => ({ getState: () => ({ text: '' }), subscribe: () => () => undefined })
}))

const editors = new Map<string, HTMLDivElement>()

/** One chat pane's composer: `target` is its focus-bus identity, `scope` its draft key. */
function PaneComposer({ scope, target }: { scope: string; target: string }) {
  const draft = useComposerDraft({
    activeQueueSessionKey: scope,
    focusKey: null,
    inputDisabled: false,
    queueEditRef: { current: null },
    sessionId: undefined
  })

  return (
    <div
      contentEditable
      data-slot="composer-rich-input"
      ref={element => {
        draft.editorRef.current = element

        if (element) {
          editors.set(target, element)
        }
      }}
    />
  )
}

function Panes({ panes }: { panes: { scope: string; target: string }[] }) {
  return panes.map(pane =>
    pane.target === 'main' ? (
      <PaneComposer key={pane.target} {...pane} />
    ) : (
      <ComposerScopeProvider
        key={pane.target}
        value={{ ...MAIN_COMPOSER_SCOPE, attachments: createComposerAttachmentScope(), target: pane.target }}
      >
        <PaneComposer {...pane} />
      </ComposerScopeProvider>
    )
  )
}

/** Type into a pane's editor and let the debounced save land (the HUD flush is the same stash path). */
function type(target: string, text: string) {
  renderComposerContents(editors.get(target)!, text)
  requestComposerDraftSync('flush', target)
}

const profile = (name: string) => ({ name, is_default: name === 'default' }) as ProfileInfo

beforeAll(() => {
  ;(window as unknown as { hermesDesktop?: unknown }).hermesDesktop ??= {}
})

beforeEach(() => {
  $sessions.set([])
  $profiles.set([profile('default'), profile('work')])
  $activeGatewayProfile.set('default')
  resetDeadSessionPrune()
  getSessionMock.mockClear()
  // A real per-lifecycle `__new__:<uuid>` key, not the legacy shared bucket.
  rotateFreshDraftKey()
})

afterEach(() => {
  cleanup()
  editors.clear()
  mainComposerScope.clear()

  for (const scope of ['tile-new-1', 'tile-new-2', $freshDraftKey.get()]) {
    clearSessionDraft(scope)
  }

  rotateFreshDraftKey()
})

describe('useComposerDraft — unsent new-chat drafts survive a tiling relayout remount', () => {
  it('keeps every unsent new chat’s own text when the panes remount after a dead-session sweep', async () => {
    markActiveComposer('main')
    // Tiles opened with "+" are minted this run and stay rowless until they send.
    markSessionCreatedThisRun('tile-new-1')
    markSessionCreatedThisRun('tile-new-2')

    const panes = [
      { scope: $freshDraftKey.get(), target: 'main' },
      { scope: 'tile-new-1', target: 'tile:tile-new-1' },
      { scope: 'tile-new-2', target: 'tile:tile-new-2' }
    ]

    const view = render(<Panes panes={panes} />)

    type('main', 'draft in the sessionless main chat')
    type('tile:tile-new-1', 'draft in tile one')
    type('tile:tile-new-2', 'draft in tile two')

    // The sidebar list changed meanwhile (another tile streamed), so the prune swept.
    await __runDeadSessionPrunePass()

    // A layout button rebuilds the split tree: every chat pane unmounts and remounts.
    view.unmount()
    editors.clear()
    render(<Panes panes={panes} />)

    expect(composerPlainText(editors.get('main')!)).toBe('draft in the sessionless main chat')
    expect(composerPlainText(editors.get('tile:tile-new-1')!)).toBe('draft in tile one')
    expect(composerPlainText(editors.get('tile:tile-new-2')!)).toBe('draft in tile two')
    expect(takeSessionDraft('tile-new-1').text).toBe('draft in tile one')
    // Neither a fresh scope nor a this-run chat is a stale reference worth a 404 probe.
    expect(getSessionMock).not.toHaveBeenCalled()
  })
})

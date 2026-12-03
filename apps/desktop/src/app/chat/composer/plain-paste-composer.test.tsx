// @vitest-environment jsdom
import { AssistantRuntimeProvider, useExternalStoreRuntime } from '@assistant-ui/react'
import type { ThreadMessageLike } from '@assistant-ui/react'
import { act, cleanup, fireEvent, render } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { I18nProvider } from '@/i18n'
import { mainComposerScope } from '@/store/composer'

import { composerPlainText, RICH_INPUT_SLOT } from './rich-editor'
import type { ChatBarState } from './types'

import { ChatBar } from './index'

afterEach(cleanup)

let pastePlain: (() => void) | undefined
beforeEach(() => {
  vi.stubGlobal('hermesDesktop', {
    onPlainTextPaste: (callback: () => void) => { pastePlain = callback; return () => { pastePlain = undefined } },
    readClipboard: vi.fn(async () => payload)
  })
})
afterEach(() => { vi.unstubAllGlobals(); mainComposerScope.clear() })
const payload = ' \n' + 'x'.repeat(49_996) + '\n '

const state: ChatBarState = {
  model: { canSwitch: false, model: '', provider: '' },
  tools: { enabled: false, label: '' },
  voice: { enabled: false, active: false }
}

function Harness({ onAttachPastedText }: { onAttachPastedText: (url: string) => boolean }) {
  // The adapter's message generic infers to `never` from an empty array, so the
  // empty store is typed explicitly. The runtime itself is only here to satisfy
  // ChatBar's provider; nothing in this test reads it.
  const runtime = useExternalStoreRuntime({
    convertMessage: (message: ThreadMessageLike) => message,
    isRunning: false,
    messages: [] as ThreadMessageLike[],
    onNew: async () => {}
  })

  return (
    <AssistantRuntimeProvider runtime={runtime}>
      <MemoryRouter>
        <I18nProvider configClient={null} initialLocale="en">
          <ChatBar
            busy={false}
            disabled={false}
            gateway={null}
            onCancel={vi.fn()}
            onSubmit={vi.fn(async () => true)}
            state={state}
            {...({ onAttachPastedText } as Record<string, unknown>)}
          />
        </I18nProvider>
      </MemoryRouter>
    </AssistantRuntimeProvider>
  )
}

describe('plain paste in the real composer', () => {
  it('delivers 50,000 characters inline through the native accelerator bridge', async () => {
    const attach = vi.fn(() => true)
    const { container } = render(<Harness onAttachPastedText={attach} />)
    const editor = container.querySelector<HTMLElement>(`[data-slot="${RICH_INPUT_SLOT}"]`)!
    editor.focus()
    await act(async () => pastePlain!())
    expect(payload.length).toBe(50_000)
    expect(composerPlainText(editor).length).toBe(payload.length)
    expect(composerPlainText(editor) === payload).toBe(true)
    expect(attach).not.toHaveBeenCalled()
    expect(mainComposerScope.$attachments.get()).toEqual([])
  })
  it('keeps normal long Ctrl+V on the upstream attachment path', () => {
    const attach = vi.fn(() => true)
    const { container } = render(<Harness onAttachPastedText={attach} />)
    const editor = container.querySelector<HTMLElement>(`[data-slot="${RICH_INPUT_SLOT}"]`)!
    Object.defineProperty(editor, 'isContentEditable', { configurable: true, value: true })
    editor.focus()
    const before = composerPlainText(editor)
    act(() => fireEvent.paste(editor, { clipboardData: { getData: () => payload, items: [], files: [] } }))
    expect(attach).toHaveBeenCalledWith(payload.trim())
    expect(composerPlainText(editor)).toBe(before)
  })
})

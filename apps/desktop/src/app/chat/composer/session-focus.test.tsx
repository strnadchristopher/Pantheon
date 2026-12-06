import { AssistantRuntimeProvider, type ThreadMessageLike, useExternalStoreRuntime } from '@assistant-ui/react'
import { act, cleanup, fireEvent, render } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { afterEach, expect, it, vi } from 'vitest'

import { I18nProvider } from '@/i18n/context'
import { type ComposerAttachmentScope, createComposerAttachmentScope } from '@/store/composer'

import { ComposerScopeProvider, MAIN_COMPOSER_SCOPE } from './scope'
import type { ChatBarProps } from './types'

import { ChatBar } from './index'

afterEach(cleanup)

interface SessionProps {
  id: string
  attachments: ComposerAttachmentScope
  submit: ChatBarProps['onSubmit']
}

function Session({ id, attachments, submit }: SessionProps) {
  const runtime = useExternalStoreRuntime({
    convertMessage: (message: ThreadMessageLike) => message,
    messages: [] as ThreadMessageLike[],
    onNew: async () => {}
  })

  return (
    <AssistantRuntimeProvider runtime={runtime}>
      <ComposerScopeProvider value={{ ...MAIN_COMPOSER_SCOPE, target: id, attachments }}>
        <ChatBar
          busy={false}
          disabled={false}
          onCancel={() => {}}
          onSubmit={submit}
          sessionId={id}
          state={{
            model: { canSwitch: false, model: '', provider: '' },
            tools: { enabled: false, label: '' },
            voice: { enabled: false, active: false }
          }}
        />
      </ComposerScopeProvider>
    </AssistantRuntimeProvider>
  )
}

it('switches writing layout per editor and submits the intact multiline draft from a resting pane', async () => {
  const submit = vi.fn<ChatBarProps['onSubmit']>(() => true)
  const main = createComposerAttachmentScope()
  const tile = createComposerAttachmentScope()

  const { container } = render(
    <MemoryRouter>
      <I18nProvider configClient={null} initialLocale="en">
        <Session attachments={main} id="main" submit={submit} />
        <Session attachments={tile} id="tile:second" submit={submit} />
      </I18nProvider>
    </MemoryRouter>
  )

  const editors = [...container.querySelectorAll<HTMLElement>('[data-slot="composer-rich-input"]')]

  const compact = () =>
    editors.map(el => el.closest('[data-slot="composer-dock"]')!.hasAttribute('data-compact-composer'))

  for (const [i, editor] of editors.entries()) {
    await act(async () => {
      editor.focus()
      editor.textContent = 'First line ' + i + '\nSecond line ' + i
      fireEvent.input(editor)
    })
  }

  const attachment = { id: 'notes', kind: 'file', label: 'notes.txt' } as const
  act(() => tile.add(attachment))
  act(() => {
    editors[0].focus()
    editors[1].focus()
    editors[0].focus()
  })
  expect(compact()).toEqual([false, true])
  expect(editors[0].textContent).toBe('First line 0\nSecond line 0')
  const send = editors[1].closest('form')!.querySelector<HTMLButtonElement>('button[type="submit"]')!
  act(() => send.focus())
  expect(compact()).toEqual([true, true])
  await act(async () => fireEvent.click(send))
  expect(submit).toHaveBeenCalledExactlyOnceWith(
    'First line 1\nSecond line 1',
    expect.objectContaining({
      attachments: [expect.objectContaining(attachment)]
    })
  )
  expect(editors[0].textContent).toBe('First line 0\nSecond line 0')
})

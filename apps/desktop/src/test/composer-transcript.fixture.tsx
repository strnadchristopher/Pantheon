import '@/app/redesign/tokens/index.css'
import '@/styles.css'
import '@/components/assistant-ui/thread/redesign.css'
import '@/app/redesign/portal-composer.css'

import { AssistantRuntimeProvider, type ThreadMessage, useExternalStoreRuntime } from '@assistant-ui/react'
import { useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { MemoryRouter } from 'react-router'

import { ChatBar } from '@/app/chat/composer'
import { FloatingComposerSurface } from '@/app/chat/composer/floating-surface'
import { ComposerScopeProvider, ComposerSurfaceProvider, MAIN_COMPOSER_SCOPE } from '@/app/chat/composer/scope'
import { PaneGroupContext } from '@/components/pane-shell/pane-visibility'
import { I18nProvider } from '@/i18n/context'
import { createComposerAttachmentScope } from '@/store/composer'

document.documentElement.dataset.shell = 'portal'
document.documentElement.classList.add('dark')

const secondScope = { ...MAIN_COMPOSER_SCOPE, attachments: createComposerAttachmentScope(), target: 'tile:second' }

function TranscriptControls() {
  const [actions, setActions] = useState(0)
  const [chartClicks, setChartClicks] = useState(0)
  const chart = useRef<HTMLCanvasElement>(null)

  useEffect(() => {
    const context = chart.current?.getContext('2d')

    if (!context) {
      return
    }

    context.clearRect(0, 0, 240, 96)
    context.fillStyle = '#7b8cf4'

    for (const [index, height] of [28, 45, 38, 64, 53, 78].entries()) {
      context.fillRect(12 + index * 38, 90 - height, 22, height)
    }
  }, [])

  return (
    <article className="mx-auto w-full max-w-lg space-y-4 rounded-xl border border-border bg-card p-4 text-card-foreground">
      <p>Synthetic transcript controls</p>
      <div className="flex flex-wrap gap-2">
        <button
          className="rounded border border-border px-2"
          onClick={() => setActions(value => value + 1)}
          type="button"
        >
          Continue
        </button>
        <input aria-label="Transcript response" className="min-w-0 rounded border border-border px-2" />
      </div>
      <p role="status">Actions: {actions}</p>
      <canvas
        aria-label="Synthetic chart"
        className="max-w-full rounded border border-border"
        height={96}
        onClick={() => setChartClicks(value => value + 1)}
        ref={chart}
        width={240}
      />
      <p role="status">Chart clicks: {chartClicks}</p>
    </article>
  )
}

function Pane({ secondary = false }: { secondary?: boolean }) {
  const id = secondary ? 'second' : 'first'
  const runtime = useExternalStoreRuntime<ThreadMessage>({ messages: [], onNew: async () => {} })

  return (
    <PaneGroupContext.Provider value={id}>
      <ComposerScopeProvider value={secondary ? secondScope : MAIN_COMPOSER_SCOPE}>
        <ComposerSurfaceProvider value={id}>
          <AssistantRuntimeProvider runtime={runtime}>
            <section
              aria-label={secondary ? 'Second pane' : 'First pane'}
              className="relative isolate min-h-0 min-w-0 flex-1 overflow-hidden border border-border bg-background p-3"
              data-chat-surface=""
              data-composer-surface-id={id}
              data-tree-group={id}
            >
              {secondary ? <p>Second transcript</p> : <TranscriptControls />}
              <FloatingComposerSurface>
                <ChatBar
                  busy={false}
                  disabled={false}
                  onCancel={() => {}}
                  onSubmit={() => true}
                  sessionId={id}
                  state={{
                    model: { canSwitch: false, model: '', provider: '' },
                    tools: { enabled: false, label: '' },
                    voice: { active: false, enabled: false }
                  }}
                />
              </FloatingComposerSurface>
            </section>
          </AssistantRuntimeProvider>
        </ComposerSurfaceProvider>
      </ComposerScopeProvider>
    </PaneGroupContext.Provider>
  )
}

createRoot(document.getElementById('root')!).render(
  <MemoryRouter>
    <I18nProvider configClient={null} initialLocale="en">
      <div className="flex h-full flex-col bg-background text-foreground">
        <header className="px-3 py-2">
          <button className="rounded border border-border px-2" type="button">
            Outside chat
          </button>
        </header>
        <main className="flex min-h-0 flex-1">
          <Pane />
          {new URLSearchParams(window.location.search).has('split') && <Pane secondary />}
        </main>
      </div>
    </I18nProvider>
  </MemoryRouter>
)

import type { PointerEventHandler, ReactElement, ReactNode } from 'react'

import { Button } from '@/components/ui/button'
import { Codicon } from '@/components/ui/codicon'
import { FadeText } from '@/components/ui/fade-text'
import { useI18n } from '@/i18n'

interface SessionTileHeaderProps {
  label: ReactNode
  onActivate(): void
  onClose?: () => void
  onDrag: PointerEventHandler<HTMLDivElement>
  paneId: string
  wrapTitle?: (title: ReactElement) => ReactNode
}

export function SessionTileHeader({ label, onActivate, onClose, onDrag, paneId, wrapTitle }: SessionTileHeaderProps) {
  const { t } = useI18n()

  const title = (
    <div
      className="flex min-w-0 flex-1 cursor-grab select-none items-center gap-1.5 px-2 text-xs font-medium text-(--ui-text-primary)"
      data-tree-tab={paneId}
      onPointerDown={onDrag}
    >
      <button
        className="flex min-w-0 flex-1 cursor-grab items-center text-start focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-(--ui-accent)"
        data-slot="session-tile-activate"
        onClick={event => {
          // The drag handler activates native pointer taps on release.
          if (event.detail === 0) onActivate()
        }}
        onKeyDown={event => {
          if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey || event.nativeEvent.isComposing) return
          if (event.key === 'Enter' || event.key === ' ') {
            event.preventDefault()
            event.stopPropagation()
            onActivate()
          }
        }}
        type="button"
      >
        <FadeText
          className="flex-1 rtl:[--fade-text-direction:to_left]"
          data-slot="session-tile-title"
          fadeWidth="1.25rem"
          measureContent
        >
          {label}
        </FadeText>
      </button>
      {onClose && (
        <Button
          aria-label={t.common.close}
          onClick={event => {
            event.stopPropagation()
            onClose()
          }}
          onPointerDown={event => event.stopPropagation()}
          size="icon-xs"
          type="button"
          variant="ghost"
        >
          <Codicon name="close" size="0.6875rem" />
        </Button>
      )}
    </div>
  )

  return wrapTitle ? wrapTitle(title) : title
}

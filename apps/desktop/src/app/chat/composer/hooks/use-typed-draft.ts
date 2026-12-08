import { type RefObject, useLayoutEffect, useRef } from 'react'

import { composerPlainText } from '../rich-editor'

import { maxSampleLength, TypedDraft } from './typed-draft'

export function useTypedDraft(
  editorRef: RefObject<HTMLDivElement | null>,
  draftScope: RefObject<string | null>
) {
  const tracker = useRef(new TypedDraft())

  useLayoutEffect(() => {
    const editor = editorRef.current

    if (!editor) {
      return
    }

    const snapshot = () =>
      (editor.textContent?.length ?? 0) > maxSampleLength ? undefined : composerPlainText(editor)
    const clear = () => tracker.current.clear()
    const before = (event: InputEvent) => {
      const text = snapshot()

      if (text === undefined) {
        clear()
      } else {
        tracker.current.before(text, draftScope.current, event)
      }
    }
    const after = (event: InputEvent) => {
      const text = snapshot()

      if (text === undefined) {
        clear()
      } else {
        tracker.current.after(text, draftScope.current, event)
      }
    }

    editor.addEventListener('beforeinput', before)
    editor.addEventListener('input', after)
    editor.addEventListener('paste', clear, true)
    editor.addEventListener('drop', clear, true)

    return () => {
      editor.removeEventListener('beforeinput', before)
      editor.removeEventListener('input', after)
      editor.removeEventListener('paste', clear, true)
      editor.removeEventListener('drop', clear, true)
      clear()
    }
  }, [draftScope, editorRef])

  return tracker.current
}

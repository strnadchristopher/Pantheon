import { describe, expect, it } from 'vitest'
import { insertPlainPaste, isPlainPasteChord } from './plain-paste'
import { composerPlainText } from './rich-editor'

describe('verbatim paste', () => {
  it('inserts all 50,000 characters at the selection, including whitespace and directive syntax', () => {
    const editor = document.createElement('div')
    editor.dataset.slot = 'composer-rich-input'
    editor.textContent = 'before replace after'
    document.body.append(editor)
    const range = document.createRange()
    range.setStart(editor.firstChild!, 7)
    range.setEnd(editor.firstChild!, 14)
    const selection = window.getSelection()!
    selection.removeAllRanges()
    selection.addRange(range)
    const text = (' \n@file:`raw` /help https://example.org ' + 'x'.repeat(50_000)).slice(0, 49_998) + '\n '
    insertPlainPaste(editor, text)
    expect(composerPlainText(editor)).toBe(`before ${text} after`)
    expect(editor.querySelector('[contenteditable=false]')).toBeNull()
    expect(selection.isCollapsed).toBe(true)
    expect(selection.anchorOffset).toBe(2)
    editor.remove()
  })
  it('claims only the explicit plain-paste chord', () => {
    const event = { key: 'V', ctrlKey: true, metaKey: false, shiftKey: true, altKey: false }
    expect(isPlainPasteChord(event)).toBe(true)
    expect(isPlainPasteChord({ ...event, shiftKey: false })).toBe(false)
  })
})

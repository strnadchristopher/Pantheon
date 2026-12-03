/** Verbatim insertion deliberately bypasses directive parsing and large-paste attachments. */
export function insertPlainPaste(editor: HTMLElement, text: string, options: { range?: Range; moveCaret?: boolean } = {}): void {
  if (!text) return
  const selection = window.getSelection()
  const range = options.range ?? (selection?.rangeCount && editor.contains(selection.anchorNode)
    ? selection.getRangeAt(0)
    : document.createRange())
  if (!options.range && (!selection?.rangeCount || !editor.contains(selection.anchorNode))) {
    range.selectNodeContents(editor)
    range.collapse(false)
  }
  range.deleteContents()
  const node = document.createTextNode(text)
  range.insertNode(node)
  range.setStartAfter(node)
  range.collapse(true)
  if (options.moveCaret !== false) {
    selection?.removeAllRanges()
    selection?.addRange(range)
  }
}

export function isPlainPasteChord(event: { key: string; ctrlKey: boolean; metaKey: boolean; shiftKey: boolean; altKey: boolean }): boolean {
  return event.key.toLowerCase() === 'v' && (event.ctrlKey || event.metaKey) && event.shiftKey && !event.altKey
}

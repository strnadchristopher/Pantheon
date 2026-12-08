export const maxSampleLength = 4000
const typedEdits = new Set([
  'insertText',
  'insertParagraph',
  'insertLineBreak',
  'insertCompositionText',
  'deleteContentBackward',
  'deleteContentForward',
  'deleteWordBackward',
  'deleteWordForward'
])

/** Text changed through a trusted editor transaction since the last empty draft. */
export class TypedDraft {
  private known = ''
  private scope: string | null = null
  private pending: string | null = null

  before(text: string, scope: string | null, event: Pick<InputEvent, 'isTrusted' | 'inputType'>) {
    this.pending = event.isTrusted && typedEdits.has(event.inputType) &&
      (text === '' || (this.scope === scope && text === this.known)) ? event.inputType : null
    this.known = ''
    this.scope = scope
  }

  after(text: string, scope: string | null, event: Pick<InputEvent, 'isTrusted' | 'inputType'>) {
    this.known = this.scope === scope && event.isTrusted && this.pending === event.inputType &&
      text.length <= maxSampleLength ? text : ''
    this.pending = null
  }

  matches(text: string, scope: string | null) {
    return Boolean(text && this.scope === scope && this.known === text)
  }

  clear() {
    this.known = ''
    this.pending = null
  }
}

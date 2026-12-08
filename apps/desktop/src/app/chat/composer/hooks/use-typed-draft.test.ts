import { describe, expect, it } from 'vitest'

import { TypedDraft } from './typed-draft'

const typing = { isTrusted: true, inputType: 'insertText' }

describe('TypedDraft', () => {
  it('recognizes typing from an empty draft only in the owning composer scope', () => {
    const draft = new TypedDraft()

    draft.before('', 'a', typing)
    draft.after('hello', 'a', typing)
    draft.before('hello', 'a', typing)
    draft.after('hello again', 'a', typing)
    expect(draft.matches('hello again', 'a')).toBe(true)
    expect(draft.matches('hello again', 'b')).toBe(false)
  })

  it('rejects mixed paste, restored drafts, and synthetic editing events', () => {
    const draft = new TypedDraft()

    draft.before('', 'a', typing)
    draft.after('hello', 'a', typing)
    draft.clear()
    draft.before('hello plus pasted text', 'a', typing)
    draft.after('hello plus pasted text!', 'a', typing)
    expect(draft.matches('hello plus pasted text!', 'a')).toBe(false)

    draft.before('a restored draft', 'a', typing)
    draft.after('a restored draft!', 'a', typing)
    expect(draft.matches('a restored draft!', 'a')).toBe(false)

    draft.before('', 'a', { ...typing, isTrusted: false })
    draft.after('programmatic input', 'a', { ...typing, isTrusted: false })
    expect(draft.matches('programmatic input', 'a')).toBe(false)

    draft.before('', 'a', typing)
    draft.after('new draft', 'a', typing)
    expect(draft.matches('new draft', 'a')).toBe(true)
  })
})

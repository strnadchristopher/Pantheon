type Highlight = { kind: 'suggested'; index: number } | { kind: 'selected'; index: number }
type HighlightAction =
  | { kind: 'reset' }
  | { kind: 'hover'; index: number }
  | { kind: 'move'; delta: number; length: number }
  | { kind: 'resize'; length: number }

export const suggestedHighlight: Highlight = { kind: 'suggested', index: 0 }

export function transitionComposerHighlight(state: Highlight, action: HighlightAction): Highlight {
  switch (action.kind) {
    case 'reset':
      return suggestedHighlight
    case 'move': {
      if (action.length <= 0) throw new Error('Cannot move a composer highlight in an empty list')
      return { kind: 'selected', index: (state.index + action.delta + action.length) % action.length }
    }
    case 'hover':
      return action.index === state.index ? state : { ...state, index: action.index }
    case 'resize': {
      const index = Math.min(state.index, Math.max(0, action.length - 1))
      return index === state.index ? state : { ...state, index }
    }
  }
}

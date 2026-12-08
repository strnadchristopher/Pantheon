// Runs through the Desktop disk-plugin API and a real transcript directive.
import { TRANSCRIPT_DIRECTIVE_AREA } from '@hermes/plugin-sdk'
import { useState } from 'react'
import { jsxs, jsx } from 'react/jsx-runtime'

function ParityBlock() {
  const [count, setCount] = useState(0)
  return jsxs('section', {
    'aria-label': 'Parity transcript block',
    'data-testid': 'parity-transcript-block',
    children: [
      jsx('button', {
        type: 'button',
        onClick: () => setCount(value => value + 1),
        children: 'Increment fixture'
      }),
      jsx('output', { children: `Activations: ${count}` })
    ]
  })
}

export default {
  id: 'parity-block',
  name: 'Parity transcript block',
  register(ctx) {
    ctx.register({
      id: 'block',
      area: TRANSCRIPT_DIRECTIVE_AREA,
      data: { name: 'parity', render: () => jsx(ParityBlock, {}) }
    })
  }
}

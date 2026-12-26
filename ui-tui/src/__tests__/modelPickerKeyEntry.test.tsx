import { PassThrough } from 'node:stream'

import { renderSync } from '@hermes/ink'
import React from 'react'
import { expect, it, vi } from 'vitest'

import { ModelPicker } from '../components/modelPicker.js'
import { DEFAULT_THEME } from '../theme.js'

const openKeyEntry = async () => {
  const request = vi.fn(async (method: string) =>
    method === 'model.options'
      ? {
          model: '',
          providers: [
            { auth_type: 'api_key', authenticated: false, key_env: 'MADE_UP_KEY', name: 'Made Up', slug: 'made-up' }
          ]
        }
      : {}
  )

  const stdin = Object.assign(new PassThrough(), { isTTY: true, ref: vi.fn(), setRawMode: vi.fn(), unref: vi.fn() })
  const stdout = Object.assign(new PassThrough(), { columns: 100, isTTY: false, rows: 30 })
  let output = ''
  stdout.on('data', chunk => {
    output += chunk.toString()
  })
  const onCancel = vi.fn()

  const element = (
    <ModelPicker gw={{ request } as any} onCancel={onCancel} onSelect={vi.fn()} sessionId={null} t={DEFAULT_THEME} />
  )

  const instance = renderSync(element, {
    patchConsole: false,
    stderr: new PassThrough() as any,
    stdin: stdin as any,
    stdout: stdout as any
  })

  const shows = (text: string) =>
    vi.waitFor(() => {
      instance.rerender(React.cloneElement(element))
      expect(output).toContain(text)
    })

  await shows('Made Up')
  stdin.write('\r')
  await shows('MADE_UP_KEY:')

  return {
    clearOutput: () => {
      output = ''
    },
    instance,
    onCancel,
    request,
    shows,
    stdin
  }
}

it('accepts a key containing q in the API key field', async () => {
  const { instance, onCancel, request, shows, stdin } = await openKeyEntry()

  try {
    for (const [i, ch] of [...'sk-qQ'].entries()) {
      stdin.write(ch)
      await shows('•'.repeat(i + 1))
    }

    stdin.write('\r')
    await vi.waitFor(() =>
      expect(request).toHaveBeenCalledWith('model.save_key', { api_key: 'sk-qQ', slug: 'made-up' })
    )
    expect(onCancel).not.toHaveBeenCalled()
  } finally {
    instance.unmount()
  }
})

it('goes back to the provider list on Esc in the API key field', async () => {
  const { clearOutput, instance, onCancel, shows, stdin } = await openKeyEntry()

  try {
    clearOutput()
    stdin.write('\u001B')
    await shows('Made Up')
    expect(onCancel).not.toHaveBeenCalled()
  } finally {
    instance.unmount()
  }
})

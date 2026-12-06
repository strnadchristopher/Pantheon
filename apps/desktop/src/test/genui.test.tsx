import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'

import { $apiRequestScope, type ResolvedOwner } from '@/api/client'
import { ComposerScopeProvider, MAIN_COMPOSER_SCOPE } from '@/app/chat/composer/scope'
import { TranscriptDirectiveLeaf } from '@/components/assistant-ui/transcript-directive'
import { discoverBundledPlugins } from '@/contrib/plugins'
import { $pluginRecords, setPluginEnabled } from '@/contrib/plugins-store'
import { registry } from '@/contrib/registry'
import type { HermesApiRequest, HermesConnection } from '@/global'
import { $connection } from '@/store/session'

import { joinBackendApiUrl } from '../../electron/backend-api-url'

vi.mock('@/contrib/runtime-loader', () => ({ watchRuntimePlugins: vi.fn() }))

const first = { connectionId: 'fixture-one', profile: 'alpha' }
const nextProfile = { ...first, profile: 'beta' }
const nextBackend = { ...first, connectionId: 'fixture-two' }
const directive = <TranscriptDirectiveLeaf text='::blocks{id="01234567"}' />
const path = '/api/plugins/hermes-genui/blocks/01234567'
const ownerName = (owner: Partial<ResolvedOwner>) => JSON.stringify([owner.connectionId, owner.profile])

function deferred() {
  let resolve!: () => void

  const promise = new Promise<void>(done => {
    resolve = done
  })

  return { promise, resolve }
}

function fixture(beforeState: (request: HermesApiRequest) => Promise<void> = async () => {}) {
  const states = new Map<string, Record<string, unknown>>()

  const api = vi.fn(async (request: HermesApiRequest): Promise<unknown> => {
    const owner = ownerName(request)

    if (request.path === path) {
      return {
        blocks: [
          { type: 'callout', text: owner },
          { type: 'form', id: 'shared', fields: [{ id: 'note', kind: 'text', label: 'Note' }] }
        ]
      }
    }

    if (request.path === path + '/state') {
      await beforeState(request)

      if (request.method === 'PUT') {
        states.set(owner, (request.body as { state: Record<string, unknown> }).state)
      }

      return { state: states.get(owner) ?? {} }
    }

    return {}
  })

  vi.stubGlobal('hermesDesktop', { api })
  $apiRequestScope.set(first)
  discoverBundledPlugins()

  return { api, states }
}

afterEach(async () => {
  cleanup()
  await setPluginEnabled('hermes-genui', false)
  $apiRequestScope.set({ connectionId: null, profile: null })
  $connection.set(null)
  vi.unstubAllGlobals()
})

test('the shipped directive draws by default and is removed on disable', async () => {
  fixture()
  expect($pluginRecords.get()['hermes-genui']).toMatchObject({ kind: 'bundled', status: 'loaded' })
  render(directive)
  expect(await screen.findByText(ownerName(first))).toBeTruthy()
  await act(() => setPluginEnabled('hermes-genui', false))
  expect(screen.queryByText(ownerName(first))).toBeNull()
})

test('simultaneous tiles sharing a session, board and slot keep separate reads and writes', async () => {
  const { states } = fixture()
  await setPluginEnabled('hermes-genui', true)
  const owners = [first, nextProfile, nextBackend]
  render(
    <>
      {owners.map(owner => (
        <section aria-label={ownerName(owner)} key={ownerName(owner)}>
          <ComposerScopeProvider value={{ ...MAIN_COMPOSER_SCOPE, ...owner }}>{directive}</ComposerScopeProvider>
        </section>
      ))}
    </>
  )

  for (const owner of owners) {
    const tile = within(screen.getByRole('region', { name: ownerName(owner) }))
    await tile.findByText(ownerName(owner))
    fireEvent.change(tile.getByRole('textbox'), { target: { value: ownerName(owner) } })
  }

  for (const owner of owners) {
    await vi.waitFor(() =>
      expect(Object.values(states.get(ownerName(owner)) ?? {})).toEqual([{ note: ownerName(owner) }])
    )
  }
})

test.each([nextProfile, nextBackend])(
  'a delayed save survives switching away and back through $connectionId/$profile',
  async other => {
    const pendingRead = deferred()
    const pendingWrite = deferred()

    const { states, api } = fixture(async request => {
      if (ownerName(request) === ownerName(first)) {
        await (request.method === 'PUT' ? pendingWrite : pendingRead).promise
      }
    })

    await setPluginEnabled('hermes-genui', true)
    render(directive)
    const original = await screen.findByRole('textbox')
    fireEvent.change(original, { target: { value: 'first draft' } })
    // Leave before the coalescing timer or the initial state GET completes.
    act(() => $apiRequestScope.set(other))
    expect(original.isConnected).toBe(false)
    const second = await screen.findByRole('textbox')
    expect((second as HTMLInputElement).value).toBe('')
    await act(async () => pendingRead.resolve())
    await vi.waitFor(() =>
      expect(api.mock.calls.some(([r]) => r.method === 'PUT' && ownerName(r) === ownerName(first))).toBe(true)
    )
    fireEvent.change(second, { target: { value: 'second draft' } })
    act(() => $apiRequestScope.set(first))
    expect(second.isConnected).toBe(false)
    const reopened = await screen.findByRole('textbox')
    await act(async () => pendingWrite.resolve())
    await vi.waitFor(() => expect((reopened as HTMLInputElement).value).toBe('first draft'))
    expect(Object.values(states.get(ownerName(other)) ?? {})).toEqual([{ note: 'second draft' }])
  }
)

test('replacing an untagged primary retires its pending reads and edits', async () => {
  const read = deferred()
  const { api } = fixture()
  $apiRequestScope.set({ connectionId: null, profile: 'alpha' })
  const old = { mode: 'remote', baseUrl: 'https://first.invalid' } as HermesConnection
  const next = { ...old, baseUrl: 'https://second.invalid' }
  $connection.set(old)
  const stateReads: string[] = []
  api.mockImplementation(async request => {
    if (request.path === path + '/state') {
      stateReads.push($connection.get()!.baseUrl)

      if (stateReads.length === 1) {
        await read.promise
      }

      return { state: {} }
    }

    if (request.path === path) {
      return { blocks: [{ type: 'form', id: 'shared', fields: [{ id: 'note', kind: 'text' }] }] }
    }

    return {}
  })
  await setPluginEnabled('hermes-genui', true)
  render(directive)
  const input = await screen.findByRole('textbox')
  fireEvent.change(input, { target: { value: 'old primary' } })
  act(() => $connection.set(next))
  const replacement = await screen.findByRole('textbox')
  expect(input.isConnected).toBe(false)
  expect((replacement as HTMLInputElement).value).toBe('')
  expect(stateReads).toEqual([old.baseUrl, next.baseUrl])
  const reads = api.mock.calls.map(([request]) => request).filter(request => request.path === path + '/state')
  expect(reads.map(request => request.expectedBaseUrl)).toEqual([old.baseUrl, next.baseUrl])
  expect(joinBackendApiUrl(old.baseUrl, reads[0].path, reads[0].expectedBaseUrl)).toBe(old.baseUrl + reads[0].path)
  expect(() => joinBackendApiUrl(next.baseUrl, reads[0].path, reads[0].expectedBaseUrl)).toThrow(/backend has changed/)
  act(() => $connection.set(old))
  await screen.findByRole('textbox')
  await act(async () => read.resolve())
  expect(api.mock.calls.filter(([r]) => r.method === 'PUT')).toEqual([])
})

test('late page discovery cannot republish the previous route after switching back', async () => {
  const late = deferred()
  const { api } = fixture()
  let firstPoll = true
  api.mockImplementation(async request => {
    if (!request.path.endsWith('/pages')) {
      return {}
    }

    const isOld = firstPoll
    firstPoll = false

    if (isOld) {
      await late.promise
    }

    const title = isOld ? 'retired navigation' : ownerName(request)

    return { pages: [{ slug: 'shared', title, kind: 'dashboard' }] }
  })

  const titles = () =>
    registry
      .getArea('routes')
      .filter(row => row.id === 'hermes-genui:hermes-genui-page-shared')
      .map(row => row.title)

  await setPluginEnabled('hermes-genui', true)
  act(() => $apiRequestScope.set(nextBackend))
  await vi.waitFor(() => expect(titles()).toEqual([ownerName(nextBackend)]))
  act(() => $apiRequestScope.set(first))
  await vi.waitFor(() => expect(titles()).toEqual([ownerName(first)]))
  await act(async () => late.resolve())
  expect(titles()).toEqual([ownerName(first)])
})

test('a failed edit is recovered only when its original board reopens', async () => {
  let refuseFirstWrite = true

  const { states, api } = fixture(async request => {
    if (request.method === 'PUT' && refuseFirstWrite) {
      refuseFirstWrite = false
      throw new Error('synthetic offline response')
    }
  })

  await setPluginEnabled('hermes-genui', true)
  render(directive)
  fireEvent.change(await screen.findByRole('textbox'), { target: { value: 'offline draft' } })
  await vi.waitFor(() => expect(refuseFirstWrite).toBe(false))
  act(() => $apiRequestScope.set(nextBackend))
  expect(((await screen.findByRole('textbox')) as HTMLInputElement).value).toBe('')
  act(() => $apiRequestScope.set(first))
  const reopened = (await screen.findByRole('textbox')) as HTMLInputElement
  await vi.waitFor(() => expect(reopened.value).toBe('offline draft'))
  fireEvent.change(reopened, { target: { value: 'saved after reconnect' } })
  await vi.waitFor(() =>
    expect(Object.values(states.get(ownerName(first)) ?? {})).toEqual([{ note: 'saved after reconnect' }])
  )
  expect(api.mock.calls.filter(([request]) => request.method === 'PUT').map(([request]) => ownerName(request))).toEqual(
    [ownerName(first), ownerName(first)]
  )
})

test('an interrupted version migration restarts against its own history on return', async () => {
  const history = deferred()
  const { api } = fixture()
  const writes: Array<{ owner: string; state: Record<string, unknown> }> = []
  api.mockImplementation(async request => {
    const owner = ownerName(request)
    const blocks = [{ type: 'checklist', title: owner, items: ['First', 'Second'] }]

    if (request.path === path) {
      return { blocks, version: 2 }
    }

    if (request.path === path + '?version=1') {
      if (owner === ownerName(first)) {
        await history.promise
      }

      return { blocks }
    }

    if (request.path === path + '/state') {
      if (request.method === 'PUT') {
        writes.push({ owner, state: (request.body as { state: Record<string, unknown> }).state })
      }

      return { state: { '0': owner === ownerName(first) ? [0] : [1] } }
    }

    return {}
  })
  await setPluginEnabled('hermes-genui', true)
  render(directive)
  await vi.waitFor(() => expect(api.mock.calls.some(([r]) => r.path === path + '?version=1')).toBe(true))
  act(() => $apiRequestScope.set(nextBackend))
  await screen.findByText(ownerName(nextBackend))
  await act(async () => history.resolve())
  expect(writes.map(write => write.owner)).toEqual([ownerName(nextBackend)])
  act(() => $apiRequestScope.set(first))
  await screen.findByText(ownerName(first))
  expect(writes.map(write => write.owner)).toEqual([ownerName(nextBackend), ownerName(first)])

  for (const [index, write] of writes.entries()) {
    const migrated = Object.entries(write.state).filter(([slot]) => slot.startsWith('k:'))
    expect(migrated.map(([, ticks]) => ticks)).toEqual([index === 0 ? [1] : [0]])
  }
})

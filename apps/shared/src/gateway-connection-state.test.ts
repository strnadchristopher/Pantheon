import assert from 'node:assert/strict'
import { test } from 'vitest'

import { Connection, type ConnectionState, transitionConnection } from './gateway-connection-state.js'
import { JsonRpcGatewayClient } from './json-rpc-gateway.js'

test('gateway connection transitions preserve redial, synchronous close, and duplicate reports', () => {
  const { Idle, Connecting, Open, Closed, Error: Failed } = Connection
  const legal: Record<ConnectionState, readonly ConnectionState[]> = {
    [Idle]: [Idle, Connecting],
    [Connecting]: [Connecting, Open, Closed, Failed],
    [Open]: [Open, Connecting, Closed],
    [Closed]: [Closed, Connecting, Open, Failed],
    [Failed]: [Failed, Connecting, Closed]
  }
  for (const current of Object.values(Connection)) {
    for (const target of Object.values(Connection)) {
      if (legal[current].includes(target)) {
        assert.equal(transitionConnection(current, target), target)
      } else {
        assert.throws(() => transitionConnection(current, target), new RegExp(`${current} -> ${target}`))
      }
    }
  }
})

class SyntheticSocket extends EventTarget {
  readyState: number = WebSocket.CONNECTING

  open() {
    this.readyState = WebSocket.OPEN
    this.dispatchEvent(new Event('open'))
  }

  close() {
    this.readyState = WebSocket.CLOSED
    this.dispatchEvent(new Event('close'))
  }
}

test('the client redials after an error and discards a close from the previous socket', async () => {
  const first = new SyntheticSocket()
  const second = new SyntheticSocket()
  const sockets = [first, second]
  const client = new JsonRpcGatewayClient({
    socketFactory: () => sockets.shift() as unknown as WebSocket,
    connectTimeoutMs: 0,
    heartbeatIntervalMs: 0,
    replay: false
  })
  const states: ConnectionState[] = []
  client.onState(state => states.push(state))

  const failed = client.connect('ws://fixture.invalid')
  first.dispatchEvent(new Event('error'))
  await assert.rejects(failed, /WebSocket error before open/)

  const pending = client.connect('ws://fixture.invalid')
  second.open()
  await pending
  first.close()
  assert.equal(client.connectionState, 'open')

  client.close()
  assert.deepEqual(states, ['idle', 'connecting', 'error', 'connecting', 'open', 'closed'])
})

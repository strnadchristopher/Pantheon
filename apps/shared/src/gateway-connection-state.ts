export const Connection = {
  Idle: 'idle',
  Connecting: 'connecting',
  Open: 'open',
  Closed: 'closed',
  Error: 'error'
} as const

export type ConnectionState = (typeof Connection)[keyof typeof Connection]

const connectionTransitions: Record<ConnectionState, readonly ConnectionState[]> = {
  [Connection.Idle]: [Connection.Connecting],
  [Connection.Connecting]: [Connection.Open, Connection.Closed, Connection.Error],
  [Connection.Open]: [Connection.Closed, Connection.Connecting],
  // A socket factory can follow a synchronous close from a connecting listener.
  // The timeout path can also receive close synchronously before publishing error.
  [Connection.Closed]: [Connection.Connecting, Connection.Open, Connection.Error],
  [Connection.Error]: [Connection.Connecting, Connection.Closed]
}

export function transitionConnection(current: ConnectionState, target: ConnectionState): ConnectionState {
  if (target !== current && !connectionTransitions[current].includes(target)) {
    throw new Error(`Invalid gateway connection transition: ${current} -> ${target}`)
  }
  return target
}

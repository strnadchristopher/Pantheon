export const ForkUpdatePhase = {
  Idle: 'idle',
  Checking: 'checking',
  Available: 'available',
  Downloading: 'downloading',
  Ready: 'ready_to_restart',
  Error: 'error'
} as const

export type ForkUpdateStatus =
  | { phase: typeof ForkUpdatePhase.Idle | typeof ForkUpdatePhase.Checking }
  | ({ buildId: string } & (
      | { phase: typeof ForkUpdatePhase.Available }
      | { phase: typeof ForkUpdatePhase.Downloading; progress: number }
      | { phase: typeof ForkUpdatePhase.Ready; waiting: boolean }
      | { phase: typeof ForkUpdatePhase.Error; error: string }
    ))

type Phase = ForkUpdateStatus['phase']
const { Idle, Checking, Available, Downloading, Ready, Error: Failed } = ForkUpdatePhase

const transitions: Record<Phase, readonly Phase[]> = {
  [Idle]: [Checking, Idle],
  [Checking]: [Idle, Available, Ready],
  [Available]: [Checking, Downloading, Idle],
  [Downloading]: [Downloading, Ready, Failed],
  // Publishing the installed or staged result can throw inside the operation.
  [Ready]: [Ready, Failed, Idle],
  [Failed]: [Downloading, Ready, Failed]
}

export function transitionForkUpdate(current: ForkUpdateStatus, target: ForkUpdateStatus): ForkUpdateStatus {
  if (!transitions[current.phase].includes(target.phase)) {
    throw new Error(`Invalid fork update transition: ${current.phase} -> ${target.phase}`)
  }
  return target
}

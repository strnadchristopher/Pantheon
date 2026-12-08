export const ConnectingOverlayPhase = {
  Live: 'live',
  TextOut: 'text-out',
  OverlayOut: 'overlay-out',
  Gone: 'gone'
} as const

export type ConnectingOverlayPhase = (typeof ConnectingOverlayPhase)[keyof typeof ConnectingOverlayPhase]

const { Live, TextOut, OverlayOut, Gone } = ConnectingOverlayPhase
const transitions: Record<ConnectingOverlayPhase, readonly ConnectingOverlayPhase[]> = {
  [Live]: [TextOut, Gone],
  [TextOut]: [OverlayOut, Live],
  [OverlayOut]: [Gone, Live],
  [Gone]: [Live]
}

export function transitionConnectingOverlay(
  current: ConnectingOverlayPhase,
  target: ConnectingOverlayPhase
): ConnectingOverlayPhase {
  if (!transitions[current].includes(target)) {
    throw new Error(`Invalid connection overlay transition: ${current} -> ${target}`)
  }

  return target
}

import type { SwitchboardControls } from '@hermes/shared'

export const switchboardProvider = 'fork-switchboard'
export const switchboardAuto = 'switchboard-auto'
export const switchboardOn = 'switchboard-on'
export const forkSubscriptionRoutes = new Set([
  'fork-auto',
  'fork-openai',
  'claude-max',
  'claude-1',
  'claude-2',
  switchboardProvider
])

export function switchboardEffort(controls: SwitchboardControls, value: string): string {
  if (
    (value === 'none' && controls.thinking.includes('off')) ||
    (value === switchboardOn && controls.thinking.includes('on')) ||
    controls.effort.some(effort => effort !== 'auto' && effort === value)
  ) {
    return value
  }

  return switchboardAuto
}

export function forkSubscriptionQueryKey(connection: null | string | undefined, profile: string) {
  return ['fork-subscriptions', `${connection ?? ''}\0${profile}`] as const
}

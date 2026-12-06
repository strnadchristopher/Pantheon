export const forkSubscriptionRoutes = new Set(['fork-auto', 'fork-openai', 'claude-1', 'claude-2', 'fork-switchboard'])

export function forkSubscriptionQueryKey(connection: null | string | undefined, profile: string) {
  return ['fork-subscriptions', `${connection ?? ''}\0${profile}`] as const
}

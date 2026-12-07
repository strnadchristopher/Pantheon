import {
  type ForkQuotaWindow,
  type ForkSubscriptionsResult,
  JSON_RPC_METHOD_NOT_FOUND,
  jsonRpcErrorReason,
  JsonRpcGatewayError
} from '@hermes/shared'
import { useStore } from '@nanostores/react'
import { useQuery } from '@tanstack/react-query'
import { useEffect, useMemo } from 'react'

import { forkSubscriptionQueryKey } from '@/lib/fork-subscriptions'
import { $activeConnectionId } from '@/store/connections'
import { requestGatewayForAgent } from '@/store/gateway'
import { setModeContext } from '@/store/interface-mode'
import { $activeGatewayProfile } from '@/store/profile'
import { $gatewayState } from '@/store/session'

import type { StatusbarItem } from './statusbar-controls'

const QUOTA_LABEL = { stale: 'Stale', unknown: 'Unknown', unsupported: 'Unsupported' }

function remaining(window: ForkQuotaWindow): string {
  if (window.status !== 'known' || window.remaining_pct == null) {
    return window.status === 'known' ? QUOTA_LABEL.unknown : QUOTA_LABEL[window.status]
  }

  return `${Math.round(window.remaining_pct)}%`
}

function useForkSubscriptionQuery(poll: boolean) {
  const connection = useStore($activeConnectionId)
  const profile = useStore($activeGatewayProfile)
  const connected = useStore($gatewayState) === 'open'

  const { data } = useQuery({
    queryKey: forkSubscriptionQueryKey(connection, profile),
    // The router supplies a profile only when the request rides a shared socket.
    // A dedicated socket already has a profile, which may have another name on the server.
    queryFn: ({ signal }) =>
      requestGatewayForAgent<ForkSubscriptionsResult>(connection, profile, 'fork.subscriptions', {}, 25_000, signal),
    enabled: connected && poll,
    refetchInterval: query => (poll && query.state.data?.enabled ? 15_000 : false),
    staleTime: 0,
    retry: (failures, error) => {
      if (error instanceof JsonRpcGatewayError && error.code === JSON_RPC_METHOD_NOT_FOUND) {
        return false
      }

      return (
        failures < 2 &&
        !['profile_mismatch', 'permission_denied', 'invalid_params'].includes(String(jsonRpcErrorReason(error) ?? ''))
      )
    }
  })

  return { connected, data }
}

// The Simple-mode bar can be collapsed before its contents ever mount.
// Discover the route's quota outside that bar so its policy can open it.
export function ForkSubscriptionStatusPolicy() {
  const { data } = useForkSubscriptionQuery(true)
  const enabled = data?.enabled === true

  useEffect(() => {
    setModeContext({ forkSubscriptions: enabled })

    return () => setModeContext({ forkSubscriptions: false })
  }, [enabled])

  return null
}

export function useForkSubscriptionStatus() {
  const { connected, data } = useForkSubscriptionQuery(false)

  return useMemo(
    () => ({
      enabled: connected && data?.enabled === true,
      items:
        connected && data?.enabled
          ? data.accounts.map((account): StatusbarItem => ({
              id: `fork-quota-${account.id}`,
              label: account.label,
              variant: 'text',
              detail: `${remaining(account.five_hour)} / ${remaining(account.weekly)}`,
              title: [
                account.label,
                account.bucket_label && `${account.bucket_label} bucket`,
                '5h remaining / weekly remaining',
                ...(account.groups ?? []).map(
                  group => `${group.label} bucket · ${remaining(group.five_hour)} / ${remaining(group.weekly)}`
                ),
                account.identity_note,
                account.age_s == null ? null : `${Math.floor(account.age_s)}s old`
              ]
                .filter(Boolean)
                .join(' · ')
            }))
          : []
    }),
    [connected, data]
  )
}

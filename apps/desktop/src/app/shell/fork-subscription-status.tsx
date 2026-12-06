import type { ForkQuotaWindow, ForkSubscriptionsResult } from '@hermes/shared'
import { useQuery } from '@tanstack/react-query'
import { useMemo } from 'react'

import { forkSubscriptionQueryKey } from '@/lib/fork-subscriptions'
import { requestGatewayForActiveRoute } from '@/store/active-route-request'

import type { StatusbarItem } from './statusbar-controls'

const QUOTA_LABEL = { stale: 'Stale', unknown: 'Unknown', unsupported: 'Unsupported' }

function remaining(window: ForkQuotaWindow): string {
  if (window.status !== 'known' || window.remaining_pct == null) {
    return window.status === 'known' ? QUOTA_LABEL.unknown : QUOTA_LABEL[window.status]
  }

  return `${Math.round(window.remaining_pct)}%`
}

export function useForkSubscriptionStatus(profile: string, connection: null | string, connected: boolean) {
  const { data } = useQuery({
    queryKey: forkSubscriptionQueryKey(connection, profile),
    queryFn: () => requestGatewayForActiveRoute<ForkSubscriptionsResult>(profile, 'fork.subscriptions', { profile }),
    enabled: connected,
    refetchInterval: query => (query.state.data?.enabled ? 15_000 : false),
    retry: false
  })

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
                ...((account.groups ?? []).map(
                  group => `${group.label} bucket · ${remaining(group.five_hour)} / ${remaining(group.weekly)}`
                )),
                account.identity_note,
                account.age_s == null ? null : `${Math.floor(account.age_s)}s old`
              ].filter(Boolean).join(' · ')
            }))
          : []
    }),
    [connected, data]
  )
}

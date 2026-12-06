import type { ForkRuntimeUpdateResult } from '@hermes/shared'
import { useStore } from '@nanostores/react'
import { useQuery } from '@tanstack/react-query'

import { $activeConnectionId } from '@/store/connections'
import { requestGatewayForAgent } from '@/store/gateway'
import { $activeGatewayProfile } from '@/store/profile'
import { $gatewayState } from '@/store/session'

export function ForkRuntimeNotice() {
  const connection = useStore($activeConnectionId)
  const profile = useStore($activeGatewayProfile)
  const connected = useStore($gatewayState) === 'open'
  const { data } = useQuery({
    queryKey: ['fork-runtime-update', connection, profile],
    queryFn: ({ signal }) => requestGatewayForAgent<ForkRuntimeUpdateResult>(
      connection, profile, 'fork.runtime_update', { profile }, 20_000, signal
    ),
    enabled: connected,
    refetchInterval: query => (query.state.data?.enabled ? 900_000 : false),
    refetchOnWindowFocus: false,
    retry: false
  })

  if (!connected || !data?.enabled || !data.available || !data.commit || !data.running_commit) {
    return null
  }

  return (
    <details className="mx-2 my-1 shrink-0 rounded-md border px-2 py-1.5 text-xs">
      <summary className="cursor-pointer font-medium">Fork inference update available</summary>
      <div className="mt-1 space-y-1 text-muted-foreground">
        <p title={data.running_commit}>Running {data.running_version} ({data.running_commit.slice(0, 12)})</p>
        <p title={data.commit}>Release {data.available}</p>
        <p>On the backend host, run <code>hermes fork-runtime check</code> to review and stage the release.</p>
      </div>
    </details>
  )
}

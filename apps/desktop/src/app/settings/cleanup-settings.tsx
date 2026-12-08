import type { CleanupStatus, CleanupUpdateParams } from '@hermes/shared/gateway-types'
import { useStore } from '@nanostores/react'
import { useEffect, useState } from 'react'

import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { useI18n } from '@/i18n'
import { Archive } from '@/lib/icons'
import { $activeConnectionId } from '@/store/connections'
import { requestGatewayForAgent } from '@/store/gateway'
import { $settingsScopeProfile } from '@/store/settings-scope'

import { ListRow, SettingsSection, ToggleRow } from './primitives'
import { SettingsCard } from './settings-card'

const thresholds = [
  ['warn_mib', 'Warn below (MiB)'],
  ['act_mib', 'Clean up below (MiB)'],
  ['critical_mib', 'Pause heavy work below (MiB)']
] as const

export function CleanupSettings() {
  const connection = useStore($activeConnectionId)
  const profile = useStore($settingsScopeProfile)

  return <CleanupSettingsOwner connection={connection} key={JSON.stringify([connection, profile])} profile={profile} />
}

function CleanupSettingsOwner({ connection, profile }: { connection: string | null; profile: string }) {
  const { locale } = useI18n()
  const [status, setStatus] = useState<CleanupStatus | null>(null)
  const [thresholdDraft, setThresholdDraft] = useState<string[]>([])
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)

  useEffect(() => {
    const abort = new AbortController()

    void requestGatewayForAgent<CleanupStatus>(
      connection, profile, 'cleanup.status', {}, undefined, abort.signal
    ).then(result => {
      if (!abort.signal.aborted) {
        setStatus(result)
        setThresholdDraft(thresholds.map(([key]) => String(result.settings[key])))
      }
    }).catch((reason: unknown) => {
      if (!abort.signal.aborted) setError(String(reason))
    })

    return () => abort.abort()
  }, [connection, profile])

  const change = async (method: 'cleanup.configure' | 'cleanup.run', updates: CleanupUpdateParams = {}) => {
    setBusy(true)
    setError('')

    try {
      const result = await requestGatewayForAgent<CleanupStatus>(connection, profile, method, { ...updates }, 120_000)
      setStatus(result)
      if (method === 'cleanup.configure' && updates.warn_mib !== undefined) {
        setThresholdDraft(thresholds.map(([key]) => String(result.settings[key])))
      }
    } catch (reason) {
      setError(String(reason))
    } finally {
      setBusy(false)
    }
  }

  const last = status?.last_run
  const numeric = thresholdDraft.map(value => Number(value))
  const canSave = numeric.length === 3 && numeric.every(value => Number.isInteger(value) && value > 0)
    && numeric[0] > numeric[1] && numeric[1] > numeric[2]
    && numeric.some((value, index) => value !== status?.settings[thresholds[index][0]])

  return (
    <SettingsSection icon={Archive} title="Disk cleanup">
      <SettingsCard classicClassName="">
        {status ? (
          <>
            <ToggleRow
              checked={status.settings.enabled}
              description="Remove eligible agent-created files when Hermes is idle or disk space is low."
              disabled={busy}
              label="Automatic cleanup"
              onChange={enabled => void change('cleanup.configure', { enabled })}
            />
            {thresholds.map(([key, label], index) => (
              <ListRow
                action={
                  <Input
                    aria-label={label}
                    disabled={busy}
                    min={1}
                    onChange={event => {
                      const value = event.currentTarget.value
                      setThresholdDraft(draft => draft.map((old, i) => i === index ? value : old))
                    }}
                    step={1}
                    type="number"
                    value={thresholdDraft[index] ?? ''}
                  />
                }
                key={key}
                title={label}
              />
            ))}
            <ListRow
              action={
                <Button
                  disabled={busy || !canSave}
                  onClick={() => void change('cleanup.configure', {
                    warn_mib: numeric[0], act_mib: numeric[1], critical_mib: numeric[2]
                  })}
                  type="button"
                  variant="secondary"
                >
                  Save thresholds
                </Button>
              }
              title="Free space thresholds"
            />
            <ListRow
              action={
                <Button disabled={busy} onClick={() => void change('cleanup.run')} type="button" variant="secondary">
                  Run now
                </Button>
              }
              description={last ? new Date(last.at).toLocaleString(locale) : 'No cleanup runs yet'}
              hint={last ? `${last.bytes_freed.toLocaleString(locale)} bytes freed · ${last.errors} errors` : undefined}
              title="Last run"
            />
          </>
        ) : !error ? <p role="status">Loading cleanup settings…</p> : null}
        {error && <p role="alert">{error}</p>}
      </SettingsCard>
    </SettingsSection>
  )
}

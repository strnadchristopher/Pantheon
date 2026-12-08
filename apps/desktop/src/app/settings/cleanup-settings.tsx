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

import { cleanupSettingsCopy } from './cleanup-settings-copy'
import { ListRow, SettingsSection, ToggleRow } from './primitives'
import { SettingsCard } from './settings-card'

type CleanupAction = 'cleanup.configure' | 'cleanup.run'

const thresholdKeys = ['warn_mib', 'act_mib', 'critical_mib'] as const

export function CleanupSettings() {
  const connection = useStore($activeConnectionId)
  const profile = useStore($settingsScopeProfile)

  return <CleanupSettingsOwner connection={connection} key={JSON.stringify([connection, profile])} profile={profile} />
}

function CleanupSettingsOwner({ connection, profile }: { connection: string | null; profile: string }) {
  const { locale } = useI18n()
  const copy = cleanupSettingsCopy(locale)
  const labels = [copy.warn, copy.act, copy.critical]
  const [status, setStatus] = useState<CleanupStatus | null>(null)
  const [thresholdDraft, setThresholdDraft] = useState<string[]>([])
  const [error, setError] = useState('')
  const [pending, setPending] = useState<CleanupAction | null>(null)
  const busy = pending !== null

  useEffect(() => {
    const abort = new AbortController()

    void requestGatewayForAgent<CleanupStatus>(
      connection, profile, 'cleanup.status', {}, undefined, abort.signal
    ).then(result => {
      if (!abort.signal.aborted) {
        setStatus(result)
        setThresholdDraft(thresholdKeys.map(key => String(result.settings[key])))
      }
    }).catch((reason: unknown) => {
      if (!abort.signal.aborted) {
        setError(String(reason))
      }
    })

    return () => abort.abort()
  }, [connection, profile])

  const change = async (method: CleanupAction, updates: CleanupUpdateParams = {}) => {
    setPending(method)
    setError('')

    try {
      const result = await requestGatewayForAgent<CleanupStatus>(connection, profile, method, { ...updates }, 120_000)
      setStatus(result)

      if (method === 'cleanup.configure' && updates.warn_mib !== undefined) {
        setThresholdDraft(thresholdKeys.map(key => String(result.settings[key])))
      }
    } catch (reason) {
      setError(String(reason))
    } finally {
      setPending(null)
    }
  }

  const last = status?.last_run
  const numeric = thresholdDraft.map(value => Number(value))

  const canSave = numeric.length === 3 && numeric.every(value => Number.isInteger(value) && value > 0)
    && numeric[0] > numeric[1] && numeric[1] > numeric[2]
    && numeric.some((value, index) => value !== status?.settings[thresholdKeys[index]])

  return (
    <SettingsSection icon={Archive} title={copy.title}>
      <SettingsCard classicClassName="">
        {status ? (
          <>
            <ToggleRow
              checked={status.settings.enabled}
              description={copy.description}
              disabled={busy}
              label={copy.automatic}
              onChange={enabled => void change('cleanup.configure', { enabled })}
            />
            {thresholdKeys.map((key, index) => (
              <ListRow
                action={
                  <Input
                    aria-label={labels[index]}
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
                title={labels[index]}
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
                  {copy.save}
                </Button>
              }
              title={copy.thresholds}
            />
            <ListRow
              action={
                <Button disabled={busy} onClick={() => void change('cleanup.run')} type="button" variant="secondary">
                  {copy.run}
                </Button>
              }
              description={last ? new Date(last.at).toLocaleString(locale) : copy.never}
              hint={last ? copy.freed(last.bytes_freed.toLocaleString(locale), last.errors.toLocaleString(locale)) : undefined}
              title={copy.last}
            />
          </>
        ) : !error ? <p role="status">{copy.loading}</p> : null}
        {status?.disk && <p role="status">{status.disk.message}</p>}
        {error && <p role="alert">{error}</p>}
      </SettingsCard>
    </SettingsSection>
  )
}

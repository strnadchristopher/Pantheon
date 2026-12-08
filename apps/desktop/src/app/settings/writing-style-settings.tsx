import { useStore } from '@nanostores/react'
import { useEffect, useState } from 'react'

import { useI18n } from '@/i18n'
import { defaultWritingStyleCopy, writingStyleCopy } from '@/i18n/writing-style'
import { $activeConnectionId } from '@/store/connections'
import { requestGatewayForAgent } from '@/store/gateway'
import { notifyError } from '@/store/notifications'
import { $settingsScopeProfile } from '@/store/settings-scope'

import { ToggleRow } from './primitives'
import { useSettingsOwner } from './profile-scope'
import { SettingsCard } from './settings-card'
import { settingElementId, SETTING_IDS } from './settings-manifest'

const key = 'agent.talk_like_me'

interface StyleSetting {
  value: boolean
  prompt: string
}

export function WritingStyleSettings({ profile: requested, visible = true }: { profile?: string; visible?: boolean }) {
  const selected = useStore($settingsScopeProfile)
  const activeConnection = useStore($activeConnectionId)
  const owner = useSettingsOwner()
  const connection = owner ? owner.connectionId ?? null : activeConnection
  const profile = owner?.profile ?? requested ?? selected

  return visible
    ? <ForProfile key={JSON.stringify([connection, profile])} connection={connection} profile={profile} />
    : null
}

function ForProfile({ connection, profile }: { connection: string | null; profile: string }) {
  const { locale } = useI18n()
  const copy = writingStyleCopy[locale] ?? defaultWritingStyleCopy
  const [status, setStatus] = useState<StyleSetting | null>(null)
  const [unavailable, setUnavailable] = useState(false)
  const [saving, setSaving] = useState(false)

  useEffect(() => {
    let active = true

    void requestGatewayForAgent<StyleSetting>(connection, profile, 'config.get', { key }).then(
      value => { if (active) { setStatus(value) } },
      () => { if (active) { setUnavailable(true) } }
    )

    return () => { active = false }
  }, [connection, profile])

  const save = async (value: boolean) => {
    setSaving(true)
    try {
      setStatus(await requestGatewayForAgent<StyleSetting>(connection, profile, 'config.set', { key, value }))
    } catch (error) {
      notifyError(error, copy.saveFailed)
    } finally {
      setSaving(false)
    }
  }

  const rules = status?.prompt?.split('\n').filter(line => line.startsWith('- ')).map(line => line.slice(2)) ?? []

  return (
    <SettingsCard classicClassName="" id={settingElementId(SETTING_IDS.chat.writingStyle)}>
      <ToggleRow
        checked={status?.value ?? false}
        description={copy.description}
        disabled={!status || saving}
        hint={unavailable ? copy.unavailable : undefined}
        label={copy.label}
        onChange={value => void save(value)}
        below={status?.value
          ? rules.length
            ? <ul className="list-disc space-y-1 ps-4">{rules.map(rule => <li key={rule}>{rule}</li>)}</ul>
            : copy.empty
          : undefined}
      />
    </SettingsCard>
  )
}

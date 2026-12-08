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
import { SETTING_IDS, settingElementId } from './settings-manifest'

const key = 'agent.talk_like_me'

interface StyleSetting {
  value: boolean
  prompt: string
}

type WritingStyleState =
  | { phase: 'loading' | 'unavailable' }
  | { phase: 'ready' | 'saving'; setting: StyleSetting }

export function WritingStyleSettings({ profile: requested, visible = true }: { profile?: string; visible?: boolean }) {
  const selected = useStore($settingsScopeProfile)
  const activeConnection = useStore($activeConnectionId)
  const owner = useSettingsOwner()
  const connection = owner ? owner.connectionId ?? null : activeConnection
  const profile = owner?.profile ?? requested ?? selected

  return visible
    ? <ForProfile connection={connection} key={JSON.stringify([connection, profile])} profile={profile} />
    : null
}

function ForProfile({ connection, profile }: { connection: string | null; profile: string }) {
  const { locale } = useI18n()
  const copy = writingStyleCopy[locale] ?? defaultWritingStyleCopy
  const [state, setState] = useState<WritingStyleState>({ phase: 'loading' })
  const status = 'setting' in state ? state.setting : null

  useEffect(() => {
    let active = true

    void requestGatewayForAgent<StyleSetting>(connection, profile, 'config.get', { key }).then(
      setting => { if (active) { setState({ phase: 'ready', setting }) } },
      () => { if (active) { setState({ phase: 'unavailable' }) } }
    )

    return () => { active = false }
  }, [connection, profile])

  const save = async (value: boolean) => {
    if (state.phase !== 'ready') {
      return
    }

    setState({ phase: 'saving', setting: state.setting })

    try {
      const setting = await requestGatewayForAgent<StyleSetting>(connection, profile, 'config.set', { key, value })

      setState({ phase: 'ready', setting })
    } catch (error) {
      setState({ phase: 'ready', setting: state.setting })
      notifyError(error, copy.saveFailed)
    }
  }

  const rules = status?.prompt?.split('\n').filter(line => line.startsWith('- ')).map(line => line.slice(2)) ?? []

  return (
    <SettingsCard classicClassName="" id={settingElementId(SETTING_IDS.chat.writingStyle)}>
      <ToggleRow
        below={status?.value
          ? rules.length
            ? <ul className="list-disc space-y-1 ps-4">{rules.map(rule => <li key={rule}>{rule}</li>)}</ul>
            : copy.empty
          : undefined}
        checked={status?.value ?? false}
        description={copy.description}
        disabled={state.phase !== 'ready'}
        hint={state.phase === 'unavailable' ? copy.unavailable : undefined}
        label={copy.label}
        onChange={value => void save(value)}
      />
    </SettingsCard>
  )
}

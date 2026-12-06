// The SDK's ctx.rest follows the foreground route on every call. The bundled
// entry also sees the transcript surface owner, including an unfocused tile.
import { useStore } from '@nanostores/react'
import { computed } from 'nanostores'
import { useMemo } from 'react'

import { $apiRequestScope } from '@/api/client'
import { pluginRest } from '@/api/plugins'
import { useComposerScope } from '@/app/chat/composer/scope'
import { $activeGatewayProfile } from '@/store/profile'
import { $connection } from '@/store/session'

import renderer from '../../../../../plugins/hermes-genui/desktop/plugin.js'

const $owner = computed([$apiRequestScope, $activeGatewayProfile], (scope, profile) => ({
  connectionId: scope.connectionId,
  profile: scope.profile ?? profile
}))

// An untagged legacy request goes through main's current primary. Retire its
// transport on a primary change, even if the same route is selected again.
let generation = 0
const $legacyPrimary = computed([$owner, $connection], (scope, descriptor) =>
  scope.connectionId ? null : { epoch: ++generation, baseUrl: descriptor?.baseUrl }
)

function bind(connectionId, profile, primary) {
  const owner = Object.freeze({ connectionId, profile, expectedBaseUrl: primary?.baseUrl })
  const current = () => Boolean(connectionId) || (Boolean(primary?.baseUrl) && $legacyPrimary.get() === primary)
  return {
    persistent: Boolean(connectionId),
    current,
    key: JSON.stringify([connectionId, profile, primary?.epoch]),
    async rest(path, options) {
      if (!current()) throw new Error('The GenUI board connection has changed')
      const result = await pluginRest(renderer.id, path, options, owner)
      if (!current()) throw new Error('The GenUI board connection has changed')
      return result
    }
  }
}

const $route = computed([$owner, $legacyPrimary], ({ connectionId, profile }, primary) =>
  bind(connectionId, profile, primary)
)

function useBoardRoute() {
  const surface = useComposerScope()
  const ambient = useStore($owner)
  const legacy = useStore($legacyPrimary)
  const connectionId = surface.connectionId ?? ambient.connectionId
  const profile = surface.profile ?? ambient.profile
  const primary = connectionId ? null : legacy
  return useMemo(() => bind(connectionId, profile, primary), [connectionId, profile, primary])
}

export default {
  ...renderer,
  register(ctx) {
    renderer.register(ctx, { useBoardRoute, watchBoardRoute: listener => $route.subscribe(listener) })
  }
}

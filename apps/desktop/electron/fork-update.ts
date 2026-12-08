import { constants, existsSync } from 'node:fs'
import { access } from 'node:fs/promises'
import path from 'node:path'

import { forkExecutable, installForkRelease, pruneForkReleases, readBuild } from './fork-release-install'
import { type ForkPlatform, type ForkRelease, isNewerBuild, parseForkRelease } from './fork-release-manifest'
import { ForkUpdatePhase, type ForkUpdateStatus, transitionForkUpdate } from './fork-update-state'
import { INTERNAL_ARG_PREFIXES } from './launch-arg-prefixes'

const DEFAULT_FEED = 'https://github.com/strnadchristopher/hermes-agent/releases/latest/download/latest.json'
const CHECK_INTERVAL_MS = 30 * 60_000

export type { ForkUpdateStatus } from './fork-update-state'

interface ForkUpdateOptions {
  platform: ForkPlatform
  home: string
  root: string
  resources: string
  argv: string[]
  feed?: string
  fetch?: typeof fetch
  publish(status: ForkUpdateStatus): void
  restartBlocked(): boolean
  restart(options: { execPath: string; args: string[] }): void
  writeShortcut?(): void
  log?(error: unknown): void
}

const lastingValueSwitches = new Set(['--profile', '--sidebar-connection', '--ozone-platform', '--password-store'])
const oneShotSwitches = new Set([
  ...INTERNAL_ARG_PREFIXES.map(prefix => prefix.replace(/=$/, '')),
  '--inspect-brk',
  '--inspect-wait',
  '--remote-debugging-pipe',
  '--remote-debugging-address',
  '--hermes-bundle-swap-relaunched',
  '--hermes-sandbox-probe',
  '--ssh-owner-nonce',
  '--update',
  '--no-restart',
  '--new-window',
  '--new-session',
  '--help',
  '--version'
])

export function forkLaunchArgs(args: readonly string[]): string[] {
  const lasting: string[] = []
  for (const [index, arg] of args.entries()) {
    const name = arg.split('=', 1)[0]!
    if (arg === '--') {break}
    if (
      !arg.startsWith('--') ||
      name.startsWith('--squirrel-') ||
      oneShotSwitches.has(name) ||
      /=hermes:\/\//i.test(arg)
    )
      {continue}
    if (arg === name && lastingValueSwitches.has(name)) {
      // Keep named settings in switch form without replaying positional arguments.
      const value = args[index + 1]
      if (value && !value.startsWith('-') && !/^hermes:\/\//i.test(value)) {lasting.push(`${name}=${value}`)}
    } else {
      lasting.push(arg)
    }
  }
  return lasting
}

export function forkRestartTarget(
  platform: ForkPlatform,
  home: string,
  root: string,
  argv: readonly string[],
  exists = existsSync
) {
  const launcher = path.join(home, '.local/bin/hermes-desktop-launch')
  return {
    execPath:
      platform === 'linux' && exists(launcher) ? launcher : path.join(root, 'current', forkExecutable(platform)),
    args: forkLaunchArgs(argv.slice(1))
  }
}

export class ForkUpdater {
  private current: ForkUpdateStatus = { phase: ForkUpdatePhase.Idle }
  private release?: ForkRelease
  private operation?: Promise<void>
  private timer?: ReturnType<typeof setTimeout>
  private restart: 'idle' | 'requested' | 'restarted' = 'idle'
  private closed = false

  constructor(private readonly options: ForkUpdateOptions) {}

  status(): ForkUpdateStatus {
    return this.current
  }

  private set(status: ForkUpdateStatus): void {
    this.current = transitionForkUpdate(this.current, status)
    this.options.publish(status)
  }

  private run(operation: () => Promise<void>, failure?: { buildId: string; error: string }): Promise<void> {
    if (this.operation) {return this.operation}
    this.operation = operation()
      .catch(cause => {
        this.options.log?.(cause)
        this.set(failure ? { phase: ForkUpdatePhase.Error, ...failure } : { phase: ForkUpdatePhase.Idle })
      })
      .finally(() => {
        this.operation = undefined
      })
    return this.operation
  }

  private fetch(url: string, timeout: number) {
    return (this.options.fetch ?? globalThis.fetch)(url, { signal: AbortSignal.timeout(timeout), cache: 'no-store' })
  }

  check(): Promise<void> {
    if (this.current.phase === ForkUpdatePhase.Ready || this.current.phase === ForkUpdatePhase.Error) {return Promise.resolve()}
    return this.run(async () => {
      const { root, resources } = this.options
      this.release = undefined
      this.set({ phase: ForkUpdatePhase.Checking })
      const [running, installed] = await Promise.all([
        readBuild(resources),
        readBuild(path.join(root, 'current/resources'))
      ])
      await pruneForkReleases(root, undefined, path.dirname(resources)).catch(() => {})
      if (installed && isNewerBuild(installed.buildId, running?.buildId)) {
        this.set({ phase: ForkUpdatePhase.Ready, buildId: installed.buildId, waiting: false })
        return
      }
      const response = await this.fetch(this.options.feed || DEFAULT_FEED, 30_000)
      if (!response.ok) {throw new Error(`Feed returned HTTP ${response.status}`)}
      this.release = parseForkRelease(await response.json())
      const { buildId } = this.release
      this.set(isNewerBuild(buildId, running?.buildId) ? { phase: ForkUpdatePhase.Available, buildId } : { phase: ForkUpdatePhase.Idle })
    })
  }

  startPolling(): void {
    const tick = async () => {
      await this.check()
      if (!this.closed) {this.timer = setTimeout(() => void tick(), CHECK_INTERVAL_MS)}
    }
    if (!this.timer) {this.timer = setTimeout(() => void tick(), 10_000)}
  }

  close(): void {
    this.closed = true
    clearTimeout(this.timer)
  }

  async act(): Promise<void> {
    if (this.current.phase === ForkUpdatePhase.Ready || (this.current.phase === ForkUpdatePhase.Error && this.restart !== 'idle')) {
      if (this.restart === 'idle') {this.restart = 'requested'}
      await this.resumeRestart(true)
      return
    }
    if (this.current.phase !== ForkUpdatePhase.Available && this.current.phase !== ForkUpdatePhase.Error) {return}
    const release = this.release
    if (!release) {return}
    const { buildId } = release
    await this.run(async () => {
      this.set({ phase: ForkUpdatePhase.Downloading, buildId, progress: 0 })
      await installForkRelease({
        ...this.options,
        release,
        fetchAsset: url => this.fetch(url, 15 * 60_000),
        progress: progress => this.set({ phase: ForkUpdatePhase.Downloading, buildId, progress }),
        runningDirectory: path.dirname(this.options.resources)
      })
      this.set({ phase: ForkUpdatePhase.Ready, buildId, waiting: false })
    }, { buildId, error: 'Could not install the update.' })
  }

  async resumeRestart(retry = false): Promise<void> {
    const status = this.current
    if (this.restart !== 'requested' || this.operation) {return}
    if (status.phase !== ForkUpdatePhase.Ready && !(status.phase === ForkUpdatePhase.Error && retry)) {return}
    const { buildId } = status
    if (this.options.restartBlocked()) {
      this.set({ phase: ForkUpdatePhase.Ready, buildId, waiting: true })
      return
    }
    const { platform, home, root, argv } = this.options
    await this.run(async () => {
      const target = forkRestartTarget(platform, home, root, argv)
      await access(target.execPath, platform === 'linux' ? constants.X_OK : constants.F_OK)
      // A reply could have started while access was pending.
      if (this.options.restartBlocked()) {
        this.set({ phase: ForkUpdatePhase.Ready, buildId, waiting: true })
        return
      }
      this.options.restart(target)
      this.restart = 'restarted'
    }, { buildId, error: 'Could not restart Hermes.' })
  }
}

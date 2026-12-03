import { constants } from 'node:fs'
import { access, readFile } from 'node:fs/promises'
import path from 'node:path'
import { execFile } from 'node:child_process'
import { randomUUID } from 'node:crypto'

export interface ForkUpdateStatus {
  runId: string
  phase: string
  progress: number
  error: string | null
  log: string
}
interface ForkUpdateDependencies {
  platform: string
  home: string
  pid: number
  quit(): void
  publish(status: ForkUpdateStatus): void
  launch?(script: string, args: string[]): Promise<void>
}
const TERMINAL = new Set(['done', 'verified', 'error'])

export class ForkUpdater {
  private active: ForkUpdateStatus | null = null
  private timer: ReturnType<typeof setInterval> | null = null
  private polling = false
  readonly directory: string
  readonly script: string

  constructor(private readonly deps: ForkUpdateDependencies) {
    this.directory = path.join(deps.home, '.local/share/hermes-desktop-fork')
    this.script = path.join(deps.home, '.local/bin/hermes-desktop-fork-update')
  }

  async available(): Promise<boolean> {
    if (this.deps.platform !== 'linux') return false
    try { await access(this.script, constants.X_OK); return true } catch { return false }
  }

  async status(): Promise<ForkUpdateStatus | null> {
    try {
      const data: unknown = JSON.parse(await readFile(path.join(this.directory, 'status.json'), 'utf8'))
      if (!data || typeof data !== 'object') return this.active
      const s = data as ForkUpdateStatus
      if (typeof s.runId !== 'string' || typeof s.phase !== 'string' || typeof s.progress !== 'number' || typeof s.log !== 'string' || !(s.error === null || typeof s.error === 'string')) return this.active
      // A previous run's ready flag must never quit this app.
      if (this.active && s.runId !== this.active.runId) return this.active
      return s
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === 'ENOENT') return this.active
      throw error
    }
  }

  async start(): Promise<ForkUpdateStatus> {
    if (this.active && !TERMINAL.has(this.active.phase)) return this.active
    const runId = randomUUID()
    this.active = { runId, phase: 'queued', progress: 0, error: null, log: '' }
    this.deps.publish(this.active)
    const launch = this.deps.launch ?? ((script, args) => new Promise<void>((resolve, reject) => {
      execFile('systemd-run', ['--user', '--collect', `--unit=hermes-desktop-fork-update-${runId}`, '--', script, ...args], error => error ? reject(error) : resolve())
    }))
    try {
      if (!await this.available()) throw new Error('Fork frontend updater is unavailable')
      await launch(this.script, ['--run-id', runId, '--wait-pid', String(this.deps.pid)])
      this.timer = setInterval(() => void this.poll(), 500)
      this.timer.unref?.()
      return this.active
    } catch (error) {
      this.active = { ...this.active, phase: 'error', error: String(error) }
      this.deps.publish(this.active)
      throw error
    }
  }

  async poll(): Promise<void> {
    if (this.polling) return
    this.polling = true
    try {
      const status = await this.status()
      if (!status || status.runId !== this.active?.runId) return
      this.active = status
      this.deps.publish(status)
      if (TERMINAL.has(status.phase) || status.phase === 'ready_to_restart') {
        this.close()
        if (status.phase === 'ready_to_restart') this.deps.quit()
      }
    } catch (error) {
      this.close()
      if (this.active) {
        this.active = { ...this.active, phase: 'error', error: `Cannot read update status: ${String(error)}` }
        this.deps.publish(this.active)
      }
    } finally { this.polling = false }
  }

  async logPath(): Promise<string | null> {
    const status = await this.status()
    if (!status?.log) return null
    const log = path.resolve(status.log)
    return path.dirname(log) === path.join(this.directory, 'logs') && path.basename(log).startsWith('update-') ? log : null
  }

  close(): void { if (this.timer) clearInterval(this.timer); this.timer = null }
}

// "Use native (GPUI) app": the Pantheon Start menu / desktop launcher opens one of two side-by-side
// apps. This flips a one-word preference (`native` | `electron`), rewrites the launcher, starts the
// other app and lets the caller quit. Mirrors apps/desktop-gpui/src/frontend_switch.rs.
import { spawn } from 'node:child_process'
import { existsSync, mkdirSync, renameSync, writeFileSync } from 'node:fs'
import path from 'node:path'

export type Frontend = 'electron' | 'native'

export interface FrontendLayout {
  /** `%LOCALAPPDATA%` on Windows, `$XDG_DATA_HOME` or `~/.local/share` on Linux. */
  data: string
  windows: boolean
}

export const NATIVE_INSTALLER_URL = (windows: boolean): string =>
  `https://github.com/strnadchristopher/Pantheon/releases/latest/download/${windows ? 'install-gpui.ps1' : 'install-gpui.sh'}`

export const nativeExe = ({ data, windows }: FrontendLayout): string =>
  windows
    ? path.join(data, 'Hermes-Fork', 'gpui', 'current', 'hermes-desktop-gpui.exe')
    : path.join(data, 'pantheon-gpui', 'current', 'hermes-desktop-gpui')

export const electronExe = ({ data, windows }: FrontendLayout): string =>
  windows
    ? path.join(data, 'Hermes-Fork', 'current', 'Hermes.exe')
    : path.join(data, 'hermes-desktop-fork', 'current', 'Hermes')

export const preferenceFile = ({ data, windows }: FrontendLayout): string =>
  windows ? path.join(data, 'Hermes-Fork', 'frontend') : path.join(data, 'pantheon-frontend')

export const desktopEntryFile = ({ data }: FrontendLayout): string =>
  path.join(data, 'applications', 'ai.nous.hermes.gpui.desktop')

export const desktopEntry = (exec: string): string =>
  `[Desktop Entry]\nType=Application\nName=Pantheon\nComment=Pantheon desktop client\nExec=${exec}\nIcon=ai.nous.hermes.gpui\nStartupWMClass=ai.nous.hermes.gpui\nCategories=Development;\nTerminal=false\n`

export function nativeInstalled(layout: FrontendLayout): boolean {
  return existsSync(nativeExe(layout))
}

// Linux rewrites the .desktop launcher. Windows rewrites Pantheon.lnk through the native app's
// bundled shortcut.ps1 (which reads the same preference file) when present.
export function applyLauncher(layout: FrontendLayout, frontend: Frontend, writeWindowsShortcut: () => void): void {
  const preference = preferenceFile(layout)
  mkdirSync(path.dirname(preference), { recursive: true })
  writeFileSync(preference, frontend)

  if (layout.windows) {
    writeWindowsShortcut()

    return
  }

  const entry = desktopEntryFile(layout)
  mkdirSync(path.dirname(entry), { recursive: true })
  const temp = `${entry}.tmp`
  writeFileSync(temp, desktopEntry(frontend === 'native' ? nativeExe(layout) : electronExe(layout)))
  renameSync(temp, entry)
}

export function launchDetached(exe: string): void {
  spawn(exe, [], { cwd: path.dirname(exe), detached: true, stdio: 'ignore' }).unref()
}

export function runNativeInstaller(windows: boolean): Promise<void> {
  const url = NATIVE_INSTALLER_URL(windows)

  const [command, args] = windows
    ? [
        'powershell.exe',
        ['-NoProfile', '-Command', `& ([scriptblock]::Create((Invoke-RestMethod -Uri '${url}'))) -NoLaunch -NoShortcut`]
      ]
    : ['bash', ['-c', `curl -fsSL '${url}' | bash`]]

  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { stdio: 'ignore', windowsHide: true })
    child.once('error', reject)
    child.once('exit', code => (code === 0 ? resolve() : reject(new Error('The native app installer failed.'))))
  })
}

import { execFile } from 'node:child_process'
import { createHash } from 'node:crypto'
import * as nodeFs from 'node:fs'
import { createRequire as createForkFsRequire } from 'node:module'
import path from 'node:path'
import { Readable, Transform } from 'node:stream'
import { pipeline } from 'node:stream/promises'
import { promisify } from 'node:util'

import {
  type BuildIdentity,
  type ForkPlatform,
  type ForkRelease,
  parseBuildIdentity,
  type ReleaseAsset
} from './fork-release-manifest'

const exec = promisify(execFile)

// Electron's patched fs treats every *.asar file as a directory, so checking,
// renaming or deleting a release tree that contains resources/app.asar fails
// (ENOENT "not found in …/app.asar"). Use the unpatched module inside Electron.
const realFs: typeof nodeFs = process.versions.electron
  ? createForkFsRequire(import.meta.url)('original-fs')
  : nodeFs
const fs = realFs.promises
const { constants, createReadStream, createWriteStream } = realFs

export const forkExecutable = (platform: ForkPlatform) => (platform === 'win32' ? 'Hermes.exe' : 'Hermes')

export async function readBuild(resources: string): Promise<BuildIdentity | undefined> {
  try {
    return parseBuildIdentity(JSON.parse(await fs.readFile(path.join(resources, 'fork-build.json'), 'utf8')))
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error
    return undefined
  }
}

export async function downloadForkAsset(
  response: Response,
  asset: ReleaseAsset,
  destination: string,
  progress: (percent: number) => void
): Promise<void> {
  if (!response.ok || !response.body) throw new Error(`Download failed (HTTP ${response.status}).`)
  const hash = createHash('sha256')
  let size = 0
  let lastPercent = -1
  const verify = new Transform({
    transform(chunk: Buffer, _encoding, done) {
      size += chunk.length
      if (size > asset.size) {
        done(new Error('Download size does not match the release.'))
        return
      }
      hash.update(chunk)
      const percent = Math.min(99, Math.floor((size * 100) / asset.size))
      if (percent !== lastPercent) {
        lastPercent = percent
        progress(percent)
      }
      done(null, chunk)
    }
  })
  await pipeline(
    Readable.fromWeb(response.body as Parameters<typeof Readable.fromWeb>[0]),
    verify,
    createWriteStream(destination)
  )
  if (size !== asset.size) throw new Error('Download size does not match the release.')
  if (hash.digest('hex') !== asset.sha256) throw new Error('Download checksum does not match the release.')
  progress(100)
}

async function containsMarker(file: string, marker: string): Promise<boolean> {
  let tail = ''
  for await (const chunk of createReadStream(file, { encoding: 'utf8' })) {
    const text = tail + chunk
    if (text.includes(marker)) return true
    tail = text.slice(1 - marker.length)
  }
  return false
}

async function verifyRelease(directory: string, platform: ForkPlatform, release: ForkRelease): Promise<void> {
  const resources = path.join(directory, 'resources')
  const dist = path.join(resources, 'app.asar.unpacked/dist')
  await fs.access(
    path.join(directory, forkExecutable(platform)),
    platform === 'linux' ? constants.X_OK : constants.F_OK
  )
  await fs.access(path.join(resources, 'app.asar'))
  const build = await readBuild(resources)
  if (build?.buildId !== release.buildId || build.commit !== release.commit)
    throw new Error('Archive build identity does not match the release.')
  if (!(await containsMarker(path.join(dist, 'electron-main.mjs'), 'hermes:walglass:get'))) {
    throw new Error('Archive is missing the WalGlass marker.')
  }
  const assets = path.join(dist, 'assets')
  for (const file of await fs.readdir(assets, { recursive: true, withFileTypes: true })) {
    if (
      file.isFile() &&
      file.name.endsWith('.js') &&
      (await containsMarker(path.join(file.parentPath, file.name), 'hermes.desktop.tiling.global.v1.'))
    )
      return
  }
  throw new Error('Archive is missing the renderer tiling marker.')
}

export interface ForkPointerFs {
  readlink: typeof fs.readlink
  symlink: typeof fs.symlink
  rename: typeof fs.rename
  unlink: typeof fs.unlink
  replaceJunction(candidate: string, pointer: string): Promise<void>
}

function ignoreMissing(error: NodeJS.ErrnoException): undefined {
  if (error.code !== 'ENOENT') throw error
}

export async function flipForkPointers(
  root: string,
  stage: string,
  platform: ForkPlatform,
  release: string,
  io: ForkPointerFs,
  afterFlip?: () => void
): Promise<Set<string>> {
  const current = path.join(root, 'current')
  const previous = path.join(root, 'previous')
  // readlink also rejects a real directory before any pointer is modified.
  const oldCurrent = await io.readlink(current).catch(ignoreMissing)
  const oldPrevious = await io.readlink(previous).catch(ignoreMissing)
  if (oldCurrent && path.resolve(root, oldCurrent) === release) {
    afterFlip?.()
    return new Set([release, ...(oldPrevious ? [path.resolve(root, oldPrevious)] : [])])
  }

  const replace = async (name: string, pointer: string, target: string, exists: boolean) => {
    const candidate = path.join(stage, name)
    await io.symlink(target, candidate, platform === 'win32' ? 'junction' : 'dir')
    if (platform === 'win32' && exists) {
      await io.replaceJunction(candidate, pointer)
    } else {
      await io.rename(candidate, pointer)
    }
  }

  const former = oldCurrent ? path.resolve(root, oldCurrent) : undefined
  if (former) await replace('next-previous', previous, former, Boolean(oldPrevious))
  let flipped = false
  try {
    await replace('next-current', current, release, Boolean(oldCurrent))
    flipped = true
    afterFlip?.()
  } catch (error) {
    if (flipped) {
      if (former) await replace('restore-current', current, former, true)
      else await io.unlink(current)
    }
    if (former) {
      if (oldPrevious) await replace('restore-previous', previous, path.resolve(root, oldPrevious), true)
      else await io.unlink(previous)
    }
    throw error
  }

  return new Set([release, ...(former ? [former] : oldPrevious ? [path.resolve(root, oldPrevious)] : [])])
}

export async function installForkRelease(options: {
  root: string
  platform: ForkPlatform
  release: ForkRelease
  fetchAsset(url: string): Promise<Response>
  progress(percent: number): void
  writeShortcut?(): void
  runningDirectory?: string
}): Promise<void> {
  const { root, platform, release } = options
  const releases = path.join(root, 'releases')
  await fs.mkdir(releases, { recursive: true })
  const stage = await fs.mkdtemp(path.join(root, '.stage-'))
  const destination = path.join(releases, release.buildId)
  let created = false
  let installed = false

  try {
    const asset = release.assets[`${platform}-x64`]
    const archive = path.join(stage, asset.name)
    await downloadForkAsset(await options.fetchAsset(asset.url), asset, archive, options.progress)
    const unpacked = path.join(stage, 'unpacked')
    await fs.mkdir(unpacked)
    const tar =
      platform === 'linux'
        ? 'tar'
        : process.env.SystemRoot
          ? path.join(process.env.SystemRoot, 'System32', 'tar.exe')
          : 'tar.exe'
    await exec(tar, ['-xf', archive, '-C', unpacked], { windowsHide: true })
    await verifyRelease(unpacked, platform, release)
    try {
      await fs.rename(unpacked, destination)
      created = true
    } catch (error) {
      if (!['EEXIST', 'ENOTEMPTY', 'EPERM'].includes((error as NodeJS.ErrnoException).code ?? '')) throw error
      await verifyRelease(destination, platform, release)
    }

    const helper = path.join(destination, 'resources', 'fork-junction.exe')
    if (platform === 'win32') await fs.access(helper)
    const keep = await flipForkPointers(
      root,
      stage,
      platform,
      destination,
      {
        readlink: fs.readlink,
        symlink: fs.symlink,
        rename: fs.rename,
        unlink: fs.unlink,
        replaceJunction: async (candidate, pointer) => {
          await exec(helper, [candidate, pointer], { windowsHide: true })
        }
      },
      options.writeShortcut
    )
    installed = true

    // A running image can still be using its directory (especially on Windows).
    // The relaunched updater cleans it up on the next check if it fell out of rotation.
    await pruneForkReleases(root, keep, options.runningDirectory).catch(() => {})
  } finally {
    await fs.rm(stage, { recursive: true, force: true }).catch(() => {})
    if (created && !installed) {
      // If restoring the pointer itself failed, leave its target launchable.
      const inUse = await fs
        .realpath(path.join(root, 'current'))
        .then(async current => current === (await fs.realpath(destination)))
        .catch((error: NodeJS.ErrnoException) => error.code !== 'ENOENT')
      if (!inUse) await fs.rm(destination, { recursive: true, force: true }).catch(() => {})
    }
  }
}

export async function pruneForkReleases(root: string, keep?: Set<string>, runningDirectory?: string): Promise<void> {
  if (!keep) {
    for (const entry of (await fs.readdir(root, { withFileTypes: true }).catch(ignoreMissing)) ?? []) {
      if (entry.isDirectory() && entry.name.startsWith('.stage-')) {
        await fs.rm(path.join(root, entry.name), { force: true, recursive: true })
      }
    }
  }
  const releases = path.join(root, 'releases')
  const live =
    keep ??
    new Set(
      await Promise.all(['current', 'previous'].map(name => fs.realpath(path.join(root, name)).catch(ignoreMissing)))
    )
  if (!keep && !(await fs.realpath(path.join(root, 'current')).catch(ignoreMissing))) return
  const retained = new Set(
    await Promise.all([...live].map(directory => directory && fs.realpath(directory).catch(ignoreMissing)))
  )
  for (const entry of await fs.readdir(releases, { withFileTypes: true })) {
    const directory = path.join(releases, entry.name)
    if (entry.isDirectory() && directory !== runningDirectory && !retained.has(await fs.realpath(directory))) {
      await fs.rm(directory, { force: true, recursive: true })
    }
  }
}

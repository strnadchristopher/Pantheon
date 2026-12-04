export type ForkPlatform = 'linux' | 'win32'

export interface BuildIdentity {
  buildId: string
  commit: string
  builtAt: string
}

export interface ReleaseAsset {
  name: string
  url: string
  sha256: string
  size: number
}

export interface ForkRelease {
  buildId: string
  commit: string
  publishedAt: string
  assets: Record<'linux-x64' | 'win32-x64', ReleaseAsset>
}

const BUILD_ID = /^\d{8}\.\d{4}-[a-f0-9]{7,40}$/
const COMMIT = /^[a-f0-9]{40}$/

function object(value: unknown): Record<string, unknown> {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) throw new Error('Invalid release metadata.')
  return value as Record<string, unknown>
}

function validBuildDate(buildId: string): boolean {
  const utc = `${buildId.slice(0, 4)}-${buildId.slice(4, 6)}-${buildId.slice(6, 8)}T${buildId.slice(9, 11)}:${buildId.slice(11, 13)}:00.000Z`
  const date = new Date(utc)
  return Number.isFinite(date.getTime()) && date.toISOString() === utc
}

function identity(value: Record<string, unknown>) {
  const { buildId, commit } = value
  if (
    typeof buildId !== 'string' ||
    !BUILD_ID.test(buildId) ||
    !validBuildDate(buildId) ||
    typeof commit !== 'string' ||
    !COMMIT.test(commit) ||
    !commit.startsWith(buildId.split('-')[1]!)
  ) {
    throw new Error('Invalid release build identity.')
  }
  return { buildId, commit }
}

function timestamp(value: unknown): string {
  if (
    typeof value !== 'string' ||
    !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z$/.test(value) ||
    !Number.isFinite(Date.parse(value))
  )
    throw new Error('Invalid release timestamp.')
  return value
}

export function parseBuildIdentity(value: unknown): BuildIdentity {
  const data = object(value)
  return { ...identity(data), builtAt: timestamp(data.builtAt) }
}

function parseAsset(value: unknown, expectedName: string): ReleaseAsset {
  const { name, url, sha256, size } = object(value)
  if (
    name !== expectedName ||
    typeof url !== 'string' ||
    !['https:', 'http:'].includes(new URL(url).protocol) ||
    typeof sha256 !== 'string' ||
    !/^[a-f0-9]{64}$/.test(sha256) ||
    typeof size !== 'number' ||
    !Number.isSafeInteger(size) ||
    size <= 0
  ) {
    throw new Error('Invalid release asset.')
  }
  return { name, url, sha256, size }
}

export function parseForkRelease(value: unknown): ForkRelease {
  const data = object(value)
  const build = identity(data)
  const assets = object(data.assets)
  return {
    ...build,
    publishedAt: timestamp(data.publishedAt),
    assets: {
      'linux-x64': parseAsset(assets['linux-x64'], `Hermes-fork-${build.buildId}-linux-x64.tar.gz`),
      'win32-x64': parseAsset(assets['win32-x64'], `Hermes-fork-${build.buildId}-win32-x64.zip`)
    }
  }
}

export function isNewerBuild(candidate: string, installed?: string): boolean {
  return !installed || (candidate !== installed && candidate.slice(0, 13) >= installed.slice(0, 13))
}

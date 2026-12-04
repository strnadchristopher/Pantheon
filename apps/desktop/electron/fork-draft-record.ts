export interface ForkDraftOwner {
  kind: 'fresh' | 'tile'
  connectionId?: string
  profile?: string
  targetProfile?: string
  cwd?: string | null
}

export interface ForkDraftRecord {
  key: string
  at: number
  text: string | null
  owner?: ForkDraftOwner
}

export interface RenderingDiagnostics {
  mode: 'hardware' | 'software'
  device: string | null
  reasons: string[]
  canClearFallback: boolean
}

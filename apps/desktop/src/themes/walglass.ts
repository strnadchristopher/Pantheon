import { mix } from '@hermes/shared/color'
import { atom } from 'nanostores'

import type { DesktopTheme, DesktopThemeColors, WalGlassPalette } from './types'

export const ARCHIE_THEME_NAME = 'archie'

const semanticTerminal = {
  red: '#ef5350',
  green: '#22c55e',
  yellow: '#f59e0b',
  brightRed: '#ff6b6b',
  brightGreen: '#4ade80',
  brightYellow: '#fbbf24'
}

function themeColors(palette: WalGlassPalette): DesktopThemeColors {
  const border = mix(palette.surface, palette.foreground, 0.18)
  const softAccent = mix(palette.surface, palette.accent, 0.2)

  return {
    background: palette.background,
    foreground: palette.foreground,
    card: palette.surface,
    cardForeground: palette.foreground,
    muted: mix(palette.surface, palette.background, 0.45),
    mutedForeground: mix(palette.foreground, palette.surface, 0.3),
    popover: palette.surface,
    popoverForeground: palette.foreground,
    primary: palette.accent,
    primaryForeground: palette.selection_text,
    secondary: mix(palette.surface, palette.accent, 0.12),
    secondaryForeground: palette.foreground,
    accent: softAccent,
    accentForeground: palette.foreground,
    border,
    input: border,
    ring: palette.accent,
    midground: palette.accent,
    midgroundForeground: palette.selection_text,
    composerRing: palette.accent,
    destructive: semanticTerminal.red,
    destructiveForeground: '#ffffff',
    sidebarBackground: palette.surface,
    sidebarBorder: border,
    userBubble: softAccent,
    userBubbleBorder: border
  }
}

export function archieThemeFromPalette(palette: WalGlassPalette): DesktopTheme {
  const colors = themeColors(palette)

  return {
    name: ARCHIE_THEME_NAME,
    label: 'Archie',
    description: 'Live WalGlass palette from this desktop',
    colors,
    darkColors: colors,
    terminal: {
      foreground: palette.foreground,
      cursor: palette.foreground,
      selectionBackground: palette.accent,
      blue: palette.accent,
      cyan: mix(palette.accent, semanticTerminal.green, 0.35),
      ...semanticTerminal
    },
    darkTerminal: {
      foreground: palette.foreground,
      cursor: palette.foreground,
      selectionBackground: palette.accent,
      blue: palette.accent,
      cyan: mix(palette.accent, semanticTerminal.green, 0.35),
      ...semanticTerminal
    }
  }
}

export const $archieTheme = atom<DesktopTheme | null>(null)

export function setArchiePalette(palette: WalGlassPalette): void {
  $archieTheme.set(archieThemeFromPalette(palette))
}

export function resetArchieTheme(): void {
  $archieTheme.set(null)
}

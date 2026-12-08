import { createInterface } from 'node:readline'
import { bundledLanguages, getSingletonHighlighter } from 'shiki'
import { createOnigurumaEngine } from 'shiki/engine/oniguruma'
import { SHIKI_COLOR_REPLACEMENTS, SHIKI_THEME } from '@/components/chat/shiki-config'
import { isLikelyProseCodeBlock } from '@/lib/markdown-code'

let highlighter
async function highlights({ language, code, dark }) {
  if (isLikelyProseCodeBlock(language, code)) {
    return { kind: 'prose' }
  }
  if (!Object.hasOwn(bundledLanguages, language)) {
    return { kind: 'plain' }
  }

  const theme = dark ? SHIKI_THEME.dark : SHIKI_THEME.light
  highlighter ??= await getSingletonHighlighter({
    langs: [],
    themes: Object.values(SHIKI_THEME),
    engine: createOnigurumaEngine(import('shiki/wasm')),
  })
  if (!highlighter.getLoadedLanguages().includes(language)) {
    await highlighter.loadLanguage(language)
  }
  const lines = highlighter.codeToTokensBase(code, {
    lang: language, theme, colorReplacements: SHIKI_COLOR_REPLACEMENTS[theme],
  })
  return { kind: 'tokens', lines: lines.map(line => line.map(token => [token.content, token.color])) }
}

for await (const frame of createInterface({ input: process.stdin, crlfDelay: Infinity })) {
  let result
  try {
    result = await highlights(JSON.parse(frame))
  } catch {
    result = { kind: 'plain' }
  }
  process.stdout.write(JSON.stringify(result) + '\n')
}

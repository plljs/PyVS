import { pathToFileURL } from 'node:url'
import * as path from 'node:path'
import * as React from 'react'

type LegacyScenarioContext = {
  scenario: string
  legacySource: string
  ui: string
  gate: string
  columns: number
}

const THEME_NAMES = [
  'dark',
  'light',
  'dark-ansi',
  'light-ansi',
  'dark-daltonized',
  'light-daltonized',
] as const

const TOKEN_NAMES = [
  'text',
  'inactive',
  'permission',
  'poem',
  'success',
  'warning',
  'error',
  'diffAdded',
  'diffRemoved',
  'selectionBg',
] as const

export async function renderLegacyTuiScenario(context: LegacyScenarioContext) {
  if (context.scenario !== 'repl.color_palette') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'REPL') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.color_palette_snapshot') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  const legacyInkModule = await import(pathToFileURL(context.legacySource).href)
  const legacyThemeModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'theme.ts')).href)

  const Box = legacyInkModule.Box
  const Text = legacyInkModule.Text
  const RawAnsi = legacyInkModule.RawAnsi
  const ThemeProvider = legacyInkModule.ThemeProvider
  const color = legacyInkModule.color
  const getTheme = legacyThemeModule.getTheme
  const themeColorToAnsi = legacyThemeModule.themeColorToAnsi

  for (const [name, value] of Object.entries({ Box, Text, RawAnsi, ThemeProvider, color, getTheme, themeColorToAnsi })) {
    if (typeof value !== 'function') {
      throw new Error(`legacy_repl_color_palette_missing_export:${name}`)
    }
  }

  const tokenRows = THEME_NAMES.map(themeName => {
    const theme = getTheme(themeName)
    return (
      <ThemeProvider key={themeName} initialState={themeName} onThemeSave={() => {}}>
        <Box flexDirection="column" width="100%" marginBottom={1}>
          <Text bold color="permission">
            theme:{themeName}
          </Text>
          <Box flexDirection="column" borderStyle="round" borderColor="subtle" paddingX={1}>
            {TOKEN_NAMES.map(tokenName => (
              <Box key={`${themeName}:${tokenName}`} width="100%">
                <Text color={tokenName} wrap="truncate-end">
                  {tokenName.padEnd(12)} {theme[tokenName]}
                </Text>
              </Box>
            ))}
            <Box>
              <Text color="inverseText" backgroundColor="selectionBg" bold>
                selected action preview
              </Text>
            </Box>
            <Box>
              <Text dimColor italic>
                dimColor resolves through inactive
              </Text>
            </Box>
            <Box>
              <Text color="warning" underline>
                underline warning
              </Text>
              <Text> </Text>
              <Text color="error" strikethrough>
                strike error
              </Text>
            </Box>
            <RawAnsi
              lines={[
                `${color('permission', themeName)('color():permission')} ${color(theme.background, themeName, 'background')('raw-background')}\x1B[0m`,
              ]}
              width={72}
            />
            <RawAnsi
              lines={[`${themeColorToAnsi(theme.poem)}themeColorToAnsi:poem\x1B[0m`]}
              width={72}
            />
          </Box>
        </Box>
      </ThemeProvider>
    )
  })

  const node = (
    <Box flexDirection="column" width="100%">
      <Text bold color="poem">
        repl.color_palette legacy ink/theme capture
      </Text>
      <Text dimColor>
        source: src/ink.ts ThemeProvider, ThemedText, ThemedBox, color(), getTheme(), themeColorToAnsi()
      </Text>
      {tokenRows}
    </Box>
  )

  return {
    node,
    columns: Math.min(Math.max(context.columns, 96), 120),
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario

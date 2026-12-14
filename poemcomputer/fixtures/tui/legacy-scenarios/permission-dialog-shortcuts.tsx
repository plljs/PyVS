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

export async function renderLegacyTuiScenario(context: LegacyScenarioContext) {
  if (context.scenario !== 'permission_dialog.shortcuts') {
    throw new Error(`unsupported_scenario:${context.scenario}`)
  }
  if (context.ui !== 'PermissionDialog') {
    throw new Error(`unsupported_ui:${context.ui}`)
  }
  if (context.gate !== 'gate.shortcut_snapshot') {
    throw new Error(`unsupported_gate:${context.gate}`)
  }

  const legacySrcRoot = path.resolve(context.legacySource, '..', '..', '..')
  const legacyConfigModule = await import(pathToFileURL(path.join(legacySrcRoot, 'utils', 'config.ts')).href)
  if (typeof legacyConfigModule.enableConfigs === 'function') {
    legacyConfigModule.enableConfigs()
  }

  const legacyModule = await import(pathToFileURL(context.legacySource).href)
  const inkModule = await import(pathToFileURL(path.join(legacySrcRoot, 'ink.ts')).href)
  const bylineModule = await import(
    pathToFileURL(path.join(legacySrcRoot, 'components', 'design-system', 'Byline.tsx')).href
  )
  const shortcutModule = await import(
    pathToFileURL(path.join(legacySrcRoot, 'components', 'design-system', 'KeyboardShortcutHint.tsx')).href
  )

  const PermissionDialog = legacyModule.PermissionDialog
  const Box = inkModule.Box
  const Text = inkModule.Text
  const Byline = bylineModule.Byline
  const KeyboardShortcutHint = shortcutModule.KeyboardShortcutHint
  for (const [name, value] of Object.entries({
    PermissionDialog,
    Box,
    Text,
    Byline,
    KeyboardShortcutHint,
  })) {
    if (typeof value !== 'function') {
      throw new Error(`legacy_permission_dialog_shortcut_missing_export:${name}`)
    }
  }

  const shortcuts = React.createElement(
    Text,
    { dimColor: true },
    React.createElement(
      Byline,
      null,
      React.createElement(KeyboardShortcutHint, { shortcut: 'Enter', action: 'approve', bold: true }),
      React.createElement(KeyboardShortcutHint, { shortcut: 'Esc', action: 'reject' }),
      React.createElement(KeyboardShortcutHint, { shortcut: '?', action: 'details' }),
    ),
  )

  const node = React.createElement(
    PermissionDialog,
    {
      title: 'Tool use',
      subtitle: 'Shortcut parity fixture',
      titleRight: shortcuts,
      innerPaddingX: 2,
    },
    React.createElement(
      Box,
      { flexDirection: 'column', paddingY: 1 },
      React.createElement(Text, null, 'Poem wants to run a command that needs confirmation.'),
      React.createElement(
        Text,
        { dimColor: true },
        React.createElement(
          Byline,
          null,
          React.createElement(KeyboardShortcutHint, { shortcut: '↑/↓', action: 'select' }),
          React.createElement(KeyboardShortcutHint, { shortcut: 'Enter', action: 'confirm' }),
          React.createElement(KeyboardShortcutHint, { shortcut: 'Esc', action: 'cancel' }),
        ),
      ),
    ),
  )

  return {
    node,
    columns: Math.max(context.columns, 96),
    renderer: 'renderToAnsiString' as const,
  }
}

export default renderLegacyTuiScenario

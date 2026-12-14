param(
  [string]$ContractPath = "fixtures/tui/legacy-tui-snapshot-contract.json",
  [string]$OutputRoot = "target/tui-legacy-snapshots",
  [string[]]$Selector = @(),
  [switch]$RunLegacyHarness
)

$ErrorActionPreference = "Stop"

function Write-JsonAndExit {
  param(
    [object]$Payload,
    [int]$ExitCode
  )
  $Payload | ConvertTo-Json -Depth 16
  exit $ExitCode
}

function Resolve-WorkspacePath {
  param([string]$PathText)
  if ([System.IO.Path]::IsPathRooted($PathText)) {
    return $PathText
  }
  return (Join-Path (Get-Location) $PathText)
}

function Convert-ToSnapshotPathText {
  param([string]$PathText)
  return $PathText.Replace("\", "/")
}

function Convert-ToFailureSummary {
  param([object[]]$Output)
  $summary = ($Output | Out-String).Trim()
  if ([string]::IsNullOrWhiteSpace($summary)) {
    return "no stderr/stdout captured"
  }
  if ($summary.StartsWith("#< CLIXML")) {
    $summary = $summary -replace '#< CLIXML', ''
    $summary = $summary -replace '<[^>]+>', ' '
    $summary = [System.Net.WebUtility]::HtmlDecode($summary)
    $summary = $summary -replace '_x000D__x000A_', ' '
    $summary = $summary -replace '_x000D_', ' '
    $summary = $summary -replace '_x000A_', ' '
  }
  $summary = $summary -replace '[\x00-\x08\x0B\x0C\x0E-\x1F]', ' '
  $summary = $summary -replace '\s+', ' '
  $blockedMatches = [regex]::Matches($summary, '(blocked:\s*.+?)(\s+\+\s+CategoryInfo|\s+所在位置|\s+At\s+\S+:\d+|\s+FullyQualifiedErrorId\s*:|$)')
  if ($blockedMatches.Count -gt 0) {
    $summary = $blockedMatches[$blockedMatches.Count - 1].Groups[1].Value
  }
  if ($summary.Length -gt 500) {
    $summary = $summary.Substring(0, 500) + "..."
  }
  return $summary
}

$resolvedContractPath = Resolve-WorkspacePath $ContractPath
if (-not (Test-Path -LiteralPath $resolvedContractPath -PathType Leaf)) {
  Write-JsonAndExit @{
    scenario = "tui_legacy_snapshot_capture"
    marker = "tui_legacy_snapshot_capture=blocked"
    blocked = $true
    blockers = @("missing_contract:$ContractPath")
    diagnostics = @("The TUI legacy snapshot contract file does not exist.")
  } 1
}

$contract = Get-Content -LiteralPath $resolvedContractPath -Raw | ConvertFrom-Json
$resolvedOutputRoot = Resolve-WorkspacePath $OutputRoot
New-Item -ItemType Directory -Force -Path $resolvedOutputRoot | Out-Null

$blockers = New-Object System.Collections.Generic.List[string]
$planned = New-Object System.Collections.Generic.List[object]
$materialized = New-Object System.Collections.Generic.List[object]
$selectors = New-Object 'System.Collections.Generic.HashSet[string]'
$requestedSelectors = New-Object 'System.Collections.Generic.HashSet[string]'
foreach ($requestedSelector in $Selector) {
  if (-not [string]::IsNullOrWhiteSpace($requestedSelector)) {
    [void]$requestedSelectors.Add($requestedSelector)
  }
}
$uiCount = 0
$gateCount = 0

if (-not $contract.scenario -or $contract.scenario -ne "tui_legacy_snapshot_capture") {
  $blockers.Add("invalid_contract:scenario")
}
if ($contract.version -ne 1) {
  $blockers.Add("invalid_contract:version")
}
if (-not $contract.collector -or $contract.collector -ne "scripts/tui/collect-legacy-tui-snapshots.ps1") {
  $blockers.Add("invalid_contract:collector")
}
if (-not $contract.runbook -or $contract.runbook -ne "fixtures/tui/legacy-tui-snapshot-runbook.md") {
  $blockers.Add("invalid_contract:runbook")
} elseif (-not (Test-Path -LiteralPath (Resolve-WorkspacePath $contract.runbook) -PathType Leaf)) {
  $blockers.Add("missing_runbook:$($contract.runbook)")
}
if (-not $contract.legacy_root -or [string]::IsNullOrWhiteSpace($contract.legacy_root)) {
  $blockers.Add("invalid_contract:legacy_root")
} elseif (-not (Test-Path -LiteralPath $contract.legacy_root -PathType Container)) {
  $blockers.Add("missing_legacy_root:$($contract.legacy_root)")
}
if (-not $contract.required_env -or $contract.required_env.Count -eq 0) {
  $blockers.Add("invalid_contract:required_env_empty")
} else {
  foreach ($requiredEnv in @("POEM_TUI_LEGACY_SNAPSHOT_OUT", "POEM_TUI_LEGACY_SOURCE", "POEM_TUI_LEGACY_SCENARIO", "POEM_TUI_LEGACY_HARNESS_COMMAND", "POEM_TUI_LEGACY_SCENARIO_MODULE", "POEM_TUI_LEGACY_BUN_BINARY")) {
    if ($contract.required_env -notcontains $requiredEnv) {
      $blockers.Add("invalid_contract:required_env_missing:$requiredEnv")
    }
  }
}
if (-not $contract.runner -or [string]::IsNullOrWhiteSpace($contract.runner.plan_only) -or [string]::IsNullOrWhiteSpace($contract.runner.real_capture) -or [string]::IsNullOrWhiteSpace($contract.runner.blocked_behavior) -or [string]::IsNullOrWhiteSpace($contract.runner.verifier)) {
  $blockers.Add("invalid_contract:runner")
}
if (-not $contract.ok_output -or $contract.ok_output.marker -ne "tui_legacy_snapshot_capture=ok" -or $contract.ok_output.blocked -ne $false) {
  $blockers.Add("invalid_contract:ok_output")
}
if (-not $contract.blocked_output -or $contract.blocked_output.marker -ne "tui_legacy_snapshot_capture=blocked" -or $contract.blocked_output.blocked -ne $true) {
  $blockers.Add("invalid_contract:blocked_output")
}
if (-not $contract.proof_schema -or $contract.proof_schema.scenario -ne "tui_legacy_snapshot_capture" -or -not $contract.proof_schema.required_snapshot_fields -or -not $contract.proof_schema.snapshot_rules) {
  $blockers.Add("invalid_contract:proof_schema")
} else {
  foreach ($requiredField in @("ui", "gate", "legacy_source", "target_snapshot", "scenario", "legacy_renderer", "capture_kind", "command", "blocker")) {
    if ($contract.proof_schema.required_snapshot_fields -notcontains $requiredField) {
      $blockers.Add("invalid_contract:proof_schema_missing_field:$requiredField")
    }
  }
  foreach ($requiredRule in @("snapshot file exists after real capture", "snapshot file is non-empty", "snapshot text includes the requested scenario", "snapshot text includes the legacy_source header", "snapshot text includes legacy_renderer from the legacy Ink/React render path", "snapshot text includes capture_kind: legacy_ink_render", "snapshot text includes legacy_static_render, legacy_renderer_export, legacy_renderer_execution, legacy_columns, and scenario_module provenance when the staticRender bridge is used", "snapshot text contains a fenced ANSI capture body", "snapshot text does not reuse Rust snapshot evidence")) {
    if ($contract.proof_schema.snapshot_rules -notcontains $requiredRule) {
      $blockers.Add("invalid_contract:proof_schema_missing_rule:$requiredRule")
    }
  }
}
if (-not $contract.forbidden_substitutes -or $contract.forbidden_substitutes.Count -eq 0) {
  $blockers.Add("invalid_contract:forbidden_substitutes_empty")
}
if (-not $contract.ui -or $contract.ui.Count -eq 0) {
  $blockers.Add("invalid_contract:ui_empty")
}

foreach ($ui in $contract.ui) {
  $uiCount += 1
  if ([string]::IsNullOrWhiteSpace($ui.name)) {
    $blockers.Add("invalid_contract:ui_missing_name")
    continue
  }
  if ([string]::IsNullOrWhiteSpace($ui.legacy_entry)) {
    $blockers.Add("invalid_contract:$($ui.name):missing_legacy_entry")
  } else {
    $legacyEntry = Resolve-WorkspacePath $ui.legacy_entry
    if (-not (Test-Path -LiteralPath $legacyEntry -PathType Leaf)) {
      $blockers.Add("missing_legacy_entry:$($ui.name):$($ui.legacy_entry)")
    }
  }
  if (-not $ui.missing_gates -or $ui.missing_gates.Count -eq 0) {
    $blockers.Add("invalid_contract:$($ui.name):missing_gates_empty")
    continue
  }
  foreach ($gate in $ui.missing_gates) {
    $gateCount += 1
    foreach ($field in @("name", "legacy_source", "target_snapshot", "scenario", "command", "blocker")) {
      if ([string]::IsNullOrWhiteSpace($gate.$field)) {
        $blockers.Add("invalid_contract:$($ui.name):missing_field:$field")
      }
    }
    $selector = "$($ui.name):$($gate.name)"
    if (-not $selectors.Add($selector)) {
      $blockers.Add("duplicate_contract_selector:$selector")
    }
    if ($requestedSelectors.Count -gt 0 -and -not $requestedSelectors.Contains($selector)) {
      continue
    }
    if ($gate.target_snapshot -and ([System.IO.Path]::IsPathRooted($gate.target_snapshot) -or $gate.target_snapshot.Contains(".."))) {
      $blockers.Add("invalid_target_snapshot:${selector}:$($gate.target_snapshot)")
    }
    if ($gate.scenario -and -not $gate.scenario.Contains(".")) {
      $blockers.Add("invalid_scenario:${selector}:$($gate.scenario)")
    }
    if ($gate.command -and ($gate.command.ToLowerInvariant().Contains("write-output 'tui_legacy_snapshot_capture=ok'") -or $gate.command.ToLowerInvariant().Contains('template:true'))) {
      $blockers.Add("forbidden_capture_command:$selector")
    }
    $legacyPath = Resolve-WorkspacePath $gate.legacy_source
    if (-not (Test-Path -LiteralPath $legacyPath -PathType Leaf)) {
      $blockers.Add("missing_legacy_source:$($ui.name):$($gate.name):$($gate.legacy_source)")
    }

    $targetPath = Join-Path $resolvedOutputRoot $gate.target_snapshot
    $targetDir = Split-Path -Parent $targetPath
    if ($targetDir) {
      New-Item -ItemType Directory -Force -Path $targetDir | Out-Null
    }

    $planned.Add([ordered]@{
      ui = $ui.name
      gate = $gate.name
      legacy_source = $gate.legacy_source
      target_snapshot = $gate.target_snapshot
      scenario = $gate.scenario
      command = $gate.command
      blocker = $gate.blocker
    })

    if ($RunLegacyHarness) {
      if (-not $gate.command) {
        $blockers.Add("missing_capture_command:$($ui.name):$($gate.name)")
        continue
      }
      $env:POEM_TUI_LEGACY_SNAPSHOT_OUT = $targetPath
      $env:POEM_TUI_LEGACY_SOURCE = $legacyPath
      $env:POEM_TUI_LEGACY_SCENARIO = $gate.scenario
      $env:POEM_TUI_LEGACY_UI = $ui.name
      $env:POEM_TUI_LEGACY_GATE = $gate.name
      $captureCommand = $gate.command
      if (-not [string]::IsNullOrWhiteSpace($env:POEM_TUI_LEGACY_HARNESS_COMMAND)) {
        $captureCommand = $env:POEM_TUI_LEGACY_HARNESS_COMMAND
      }
      $encodedCommand = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($captureCommand))
      $captureStdout = [System.IO.Path]::GetTempFileName()
      $captureStderr = [System.IO.Path]::GetTempFileName()
      $process = Start-Process -FilePath "powershell.exe" -ArgumentList @("-NoProfile", "-EncodedCommand", $encodedCommand) -Wait -PassThru -WindowStyle Hidden -RedirectStandardOutput $captureStdout -RedirectStandardError $captureStderr
      $captureExitCode = $process.ExitCode
      $captureOutput = @()
      if (Test-Path -LiteralPath $captureStdout -PathType Leaf) {
        $captureOutput += Get-Content -LiteralPath $captureStdout -Raw
      }
      if (Test-Path -LiteralPath $captureStderr -PathType Leaf) {
        $captureOutput += Get-Content -LiteralPath $captureStderr -Raw
      }
      Remove-Item -LiteralPath $captureStdout, $captureStderr -Force -ErrorAction SilentlyContinue
      if ($captureExitCode -ne 0) {
        $captureReason = Convert-ToFailureSummary $captureOutput
        $blockers.Add("capture_command_failed:$($ui.name):$($gate.name):exit=$($captureExitCode):$captureReason")
        continue
      }
      if (-not (Test-Path -LiteralPath $targetPath -PathType Leaf)) {
        $blockers.Add("missing_target_snapshot:$($ui.name):$($gate.name):$($gate.target_snapshot)")
        continue
      }
      $snapshot = Get-Item -LiteralPath $targetPath
      if ($snapshot.Length -eq 0) {
        $blockers.Add("empty_target_snapshot:$($ui.name):$($gate.name):$($gate.target_snapshot)")
        continue
      }
      $snapshotText = Get-Content -LiteralPath $targetPath -Raw
      if ($snapshotText -match 'template:true' -or $snapshotText -match 'Rust snapshot reused as legacy evidence') {
        $blockers.Add("forbidden_target_snapshot_content:$($ui.name):$($gate.name):$($gate.target_snapshot)")
        continue
      }
      if ($snapshotText -notmatch [regex]::Escape($gate.scenario)) {
        $blockers.Add("target_snapshot_missing_scenario:$($ui.name):$($gate.name):$($gate.scenario)")
        continue
      }
      $expectedLegacySourceText = Convert-ToSnapshotPathText $gate.legacy_source
      if ($snapshotText -notmatch "legacy_source:\s*$([regex]::Escape($expectedLegacySourceText))") {
        $blockers.Add("target_snapshot_missing_legacy_source:$($ui.name):$($gate.name):$($gate.legacy_source)")
        continue
      }
      if ($snapshotText -notmatch "legacy_renderer:\s*(Ink|React|staticRender|renderToAnsiString|renderToString)") {
        $blockers.Add("target_snapshot_missing_legacy_renderer:$($ui.name):$($gate.name):$($gate.target_snapshot)")
        continue
      }
      if ($snapshotText -notmatch "capture_kind:\s*legacy_ink_render") {
        $blockers.Add("target_snapshot_missing_capture_kind:$($ui.name):$($gate.name):$($gate.target_snapshot)")
        continue
      }
      if ($snapshotText -match "legacy_static_render:") {
        $missingStaticRenderField = $null
        foreach ($staticRenderField in @(
            "scenario_module:\s*\S+",
            "scenario_module_bytes:\s*[1-9]\d*",
            "legacy_static_render_bytes:\s*[1-9]\d*",
            "legacy_renderer_module:\s*\S*src/utils/staticRender\.tsx",
            "legacy_renderer_export:\s*(renderToAnsiString|renderToString)",
            "legacy_renderer_execution:\s*(renderToAnsiString|renderToString)(\+legacyInkFrameFallback)?",
            "legacy_columns:\s*[1-9]\d*",
            "legacy_source_bytes:\s*[1-9]\d*",
            "capture_body_format:\s*fenced_ansi",
            '```ansi'
          )) {
          if ($snapshotText -notmatch $staticRenderField) {
            $missingStaticRenderField = $staticRenderField
            break
          }
        }
        if ($missingStaticRenderField) {
          $blockers.Add("target_snapshot_missing_static_render_bridge_provenance:$($ui.name):$($gate.name):$($gate.target_snapshot):$missingStaticRenderField")
          continue
        }
      }
      if ($snapshotText -match [regex]::Escape("Fixture: fixtures/tui/") -or $snapshotText -match [regex]::Escape("target/tui-legacy-snapshots")) {
        $blockers.Add("target_snapshot_looks_like_audit_or_rust_fixture:$($ui.name):$($gate.name):$($gate.target_snapshot)")
        continue
      }
      $materialized.Add([ordered]@{
        ui = $ui.name
        gate = $gate.name
        target_snapshot = $gate.target_snapshot
        bytes = $snapshot.Length
      })
    } else {
      $blockers.Add("legacy_harness_not_run:$($ui.name):$($gate.name)")
    }
  }
}

$summary = [ordered]@{
  ui_count = $uiCount
  gate_count = $gateCount
  planned_count = $planned.Count
  materialized_count = $materialized.Count
  blocker_count = $blockers.Count
  run_legacy_harness = [bool]$RunLegacyHarness
}

if ($blockers.Count -gt 0) {
  $report = [ordered]@{
    scenario = "tui_legacy_snapshot_capture"
    marker = "tui_legacy_snapshot_capture=blocked"
    blocked = $true
    contract = $ContractPath
    output_root = $OutputRoot
    summary = $summary
    planned = $planned
    materialized = $materialized
    blockers = $blockers
    diagnostics = @(
      "This script only produces passing TUI legacy snapshot evidence after a real legacy Ink/React harness renders the requested states.",
      "Run with -RunLegacyHarness only when the legacy PoemAI project can render each scenario and write POEM_TUI_LEGACY_SNAPSHOT_OUT.",
      "Set POEM_TUI_LEGACY_HARNESS_COMMAND to a real legacy Ink/React renderer command; otherwise each gate keeps its blocked contract command.",
      "The workspace staticRender bridge command is: powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/tui/invoke-legacy-tui-static-render.ps1, and it still requires a real POEM_TUI_LEGACY_SCENARIO_MODULE.",
      "Every materialized snapshot must include scenario, legacy_source, legacy_renderer, capture_kind: legacy_ink_render, and staticRender bridge provenance headers when that bridge is used."
    )
    forbidden_substitutes = $contract.forbidden_substitutes
  }
  $blockedPath = Join-Path $resolvedOutputRoot "tui-legacy-snapshot-capture.blocked.json"
  $report | ConvertTo-Json -Depth 16 | Set-Content -LiteralPath $blockedPath -Encoding UTF8
  Write-JsonAndExit $report 1
}

Write-JsonAndExit ([ordered]@{
  scenario = "tui_legacy_snapshot_capture"
  marker = "tui_legacy_snapshot_capture=ok"
  blocked = $false
  contract = $ContractPath
  output_root = $OutputRoot
  summary = $summary
  materialized = $materialized
  diagnostics = @("All requested legacy TUI snapshots were materialized by the external legacy Ink harness.")
}) 0

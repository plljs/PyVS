# Computer Use permission helper for Poem (POEMAI_COMPUTER_USE_PERMISSION_COMMAND).
#
# Protocol:
#   stdin : JSON request built by permission_request_payload (crates/poem-mcp/src/computer_use.rs)
#   stdout: JSON response read by normalize_permission_grants / permission_response_output
#   exit  : always 0 (run_json_command treats non-zero exit as an error; the Rust side
#           must see a clean deny response rather than an error)
#
# DENY BY DEFAULT. The only code path that emits a grant is the Yes branch of the
# consent dialog. -DryRun never shows the dialog and never grants.

[CmdletBinding()]
param(
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'

# Literal deny-all response. Printed by the outer catch if anything else fails.
$FallbackDenyJson = '{"granted":[],"denied":[],"flags":{"clipboard_read":false,"clipboard_write":false,"system_key_combos":false},"userConsented":false,"teachModeActive":false,"reason":"permission_script_error"}'

$script:Emitted = $false

function Write-StdoutText([string]$Text) {
    $bytes = (New-Object System.Text.UTF8Encoding($false)).GetBytes($Text)
    $script:Emitted = $true
    $out = [Console]::OpenStandardOutput()
    $out.Write($bytes, 0, $bytes.Length)
    $out.Flush()
}

function Write-Diag([string]$Text) {
    try { [Console]::Error.WriteLine($Text) } catch { }
}

function Get-Prop($Object, [string]$Name) {
    if ($null -eq $Object) { return $null }
    $prop = $Object.PSObject.Properties[$Name]
    if ($null -eq $prop) { return $null }
    return $prop.Value
}

function Get-Str($Object, [string]$Name) {
    $v = Get-Prop $Object $Name
    if ($v -is [string]) { return $v.Trim() }
    return ''
}

function Get-Bool($Object, [string]$Name) {
    $v = Get-Prop $Object $Name
    return (($v -is [bool]) -and $v)
}

# Lowercased identifiers used to match an app against the policy-denied list.
function Get-Keys($Entry) {
    $keys = @()
    if ($Entry -is [string]) {
        if ($Entry.Trim()) { $keys += $Entry.Trim().ToLowerInvariant() }
        return $keys
    }
    foreach ($f in 'bundleId', 'displayName', 'requestedName') {
        $v = Get-Str $Entry $f
        if ($v) { $keys += $v.ToLowerInvariant() }
    }
    $resolved = Get-Prop $Entry 'resolved'
    foreach ($f in 'bundleId', 'displayName') {
        $v = Get-Str $resolved $f
        if ($v) { $keys += $v.ToLowerInvariant() }
    }
    return $keys
}

function Get-AppEntry($App) {
    if ($App -is [string]) {
        $s = $App.Trim()
        if (-not $s) { return $null }
        return @{ BundleId = $s; DisplayName = $s; ProposedTier = '' }
    }
    $resolved = Get-Prop $App 'resolved'
    $bundle = Get-Str $App 'bundleId'
    $name = Get-Str $App 'displayName'
    if ($resolved -ne $null) {
        if (-not $bundle) { $bundle = Get-Str $resolved 'bundleId' }
        if (-not $name) { $name = Get-Str $resolved 'displayName' }
    }
    if (-not $name) { $name = Get-Str $App 'requestedName' }
    if (-not $name) { $name = $bundle }
    if (-not $bundle) { $bundle = $name }
    if (-not $name) { return $null }
    return @{ BundleId = $bundle; DisplayName = $name; ProposedTier = (Get-Str $App 'proposedTier') }
}

# Tier semantics (computer_use.rs tier enum ~171, tier_satisfies ~6551):
#   read  : screenshots only, no input
#   click : left click, scroll, pointer movement; no keyboard, right/middle or modifier clicks
#   full  : full mouse and keyboard input (type, key, hold_key, paste)
# On Yes, the grant is exactly the tier the policy proposed (proposedTier): read for
# browser/trading apps, click for terminals, full for everything else. The script never
# raises a tier above proposedTier. An unknown or missing proposedTier falls back to click.
# The Rust side clamps again with restrict_tier_to_default (~3357).
function Get-GrantTier([string]$Proposed) {
    if ($Proposed -eq 'read') { return 'read' }
    if ($Proposed -eq 'full') { return 'full' }
    return 'click'
}

function Get-TierText([string]$Tier) {
    if ($Tier -eq 'read') { return 'read (screenshots only)' }
    if ($Tier -eq 'full') { return 'full (click, type, press keys)' }
    return 'click (click, scroll, move pointer; no typing)'
}

function Show-ConsentDialog([string]$Text) {
    Add-Type -AssemblyName System.Windows.Forms
    Add-Type -AssemblyName System.Drawing
    $owner = New-Object System.Windows.Forms.Form
    try {
        $owner.TopMost = $true
        $owner.ShowInTaskbar = $false
        $owner.StartPosition = 'CenterScreen'
        $owner.Opacity = 0
        $owner.Size = New-Object System.Drawing.Size(1, 1)
        $owner.Show()
        $owner.Activate()
        $result = [System.Windows.Forms.MessageBox]::Show(
            $owner,
            $Text,
            'Computer Use access request',
            [System.Windows.Forms.MessageBoxButtons]::YesNo,
            [System.Windows.Forms.MessageBoxIcon]::Warning,
            [System.Windows.Forms.MessageBoxDefaultButton]::Button2)
        return ($result -eq [System.Windows.Forms.DialogResult]::Yes)
    }
    finally {
        $owner.Dispose()
    }
}

function Invoke-Main {
    # Initialised before the try so the catch can report the requested apps even if parsing fails early.
    $requestedApps = @()
    try {
        try { [Console]::InputEncoding = [System.Text.Encoding]::UTF8 } catch { }
        $raw = [Console]::In.ReadToEnd()
        if (-not $raw -or -not $raw.Trim()) { throw 'empty stdin' }
        $payload = ConvertFrom-Json -InputObject $raw
        if ($payload -isnot [System.Management.Automation.PSCustomObject]) { throw 'request is not a JSON object' }

        $reason = Get-Str $payload 'reason'
        if (-not $reason) { $reason = '(no reason given)' }

        # Policy-denied list (from the request). Apps matching it are never granted.
        $policyList = @()
        $policyRaw = Get-Prop $payload 'policyDenied'
        if ($policyRaw) { $policyList = @($policyRaw) }
        $policyKeys = @{}
        $policyEntries = @()
        foreach ($p in $policyList) {
            $pe = Get-AppEntry $p
            if ($null -eq $pe) { continue }
            $policyEntries += $pe
            foreach ($k in (Get-Keys $p)) { $policyKeys[$k] = $true }
        }

        # Requested apps. Only these can ever be granted.
        $appList = @()
        $appsRaw = Get-Prop $payload 'apps'
        if ($appsRaw) { $appList = @($appsRaw) }
        $requestedApps = @()
        $seen = @{}
        foreach ($a in $appList) {
            $entry = Get-AppEntry $a
            if ($null -eq $entry) { continue }
            $isPolicy = $false
            foreach ($k in (Get-Keys $a)) { if ($policyKeys.ContainsKey($k)) { $isPolicy = $true } }
            if ($isPolicy) { continue }
            $dedupKey = $entry.BundleId.ToLowerInvariant()
            if ($seen.ContainsKey($dedupKey)) { continue }
            $seen[$dedupKey] = $true
            $requestedApps += $entry
        }

        # Requested flags. Only these can ever be granted.
        $reqFlags = Get-Prop $payload 'requestedFlags'
        $flagReq = [ordered]@{
            clipboard_read    = (Get-Bool $reqFlags 'clipboardRead')
            clipboard_write   = (Get-Bool $reqFlags 'clipboardWrite')
            system_key_combos = (Get-Bool $reqFlags 'systemKeyCombos')
        }

        $summary = @()
        $summary += 'Computer Use access request'
        $summary += ''
        $summary += 'Reason: ' + $reason
        $summary += ''
        $summary += 'Apps requested:'
        if ($requestedApps.Count -eq 0) { $summary += '  (none)' }
        foreach ($e in $requestedApps) {
            $summary += '  - ' + $e.DisplayName + ' [' + (Get-GrantTier $e.ProposedTier) + ']'
        }
        $summary += ''
        $summary += 'Flags requested:'
        $anyFlag = $false
        if ($flagReq.clipboard_read) { $summary += '  - Read the clipboard'; $anyFlag = $true }
        if ($flagReq.clipboard_write) { $summary += '  - Write to the clipboard'; $anyFlag = $true }
        if ($flagReq.system_key_combos) { $summary += '  - Send system key combinations'; $anyFlag = $true }
        if (-not $anyFlag) { $summary += '  (none)' }
        $summary += ''
        $summary += 'Policy-denied (will NOT be granted):'
        if ($policyEntries.Count -eq 0) { $summary += '  (none)' }
        foreach ($p in $policyEntries) { $summary += '  - ' + $p.DisplayName }

        $summaryText = $summary -join "`n"

        # Decide whether anything can be granted at all. No apps means no dialog.
        $approved = $false
        if ($requestedApps.Count -eq 0) {
            Write-Diag 'No requestable apps after policy filtering; denying without a dialog.'
        }
        elseif ($DryRun) {
            Write-Diag 'DRY RUN: consent dialog not shown, nothing will be granted.'
            Write-Diag $summaryText
        }
        else {
            if (-not [Environment]::UserInteractive) { throw 'no interactive desktop' }
            $appLines = (($requestedApps | ForEach-Object { '  - ' + $_.DisplayName + ': ' + (Get-TierText (Get-GrantTier $_.ProposedTier)) }) -join "`n")
            $dialogText = "Poem is asking to allow Computer Use (the agent operates your apps).`n`n" +
                "Apps requested and the access each one gets:`n" + $appLines + "`n`n" +
                "Access levels:`n" +
                "  read = screenshots only`n" +
                "  click = click, scroll and move the pointer`n" +
                "  full = click, type and press keys`n`n" +
                "The agent works on a hidden desktop you cannot see. It will not move your real mouse or keyboard.`n" +
                "If you allow, this access lasts for this session only.`n`n" +
                "Reason: " + $reason + "`n`n" +
                "Click Yes to allow, or No to deny (No is the default).`n`n" +
                "---- 中文 ----`n" +
                "Poem 请求开启电脑操作功能（代理代你操作应用）。`n`n" +
                "请求的应用及其权限：`n" + $appLines + "`n`n" +
                "权限等级：`n" +
                "  read = 仅截图`n" +
                "  click = 点击、滚动、移动鼠标指针`n" +
                "  full = 点击、输入文字、按键`n`n" +
                "代理在您看不见的隐藏桌面上工作，不会移动您真实的鼠标或键盘。`n" +
                "若允许，此权限仅在本次会话内有效。`n`n" +
                "理由：" + $reason + "`n`n" +
                "点击「是」允许，点击「否」拒绝（默认选项为「否」）。"
            if ($flagReq.clipboard_read -or $flagReq.clipboard_write -or $flagReq.system_key_combos) {
                $dialogText += "`n`nAlso requested:"
                if ($flagReq.clipboard_read) { $dialogText += "`n  - Read the clipboard" }
                if ($flagReq.clipboard_write) { $dialogText += "`n  - Write to the clipboard" }
                if ($flagReq.system_key_combos) { $dialogText += "`n  - Send system key combinations" }
            }
            if ($policyEntries.Count -gt 0) {
                $dialogText += "`n`nBlocked by policy (not granted): " + (($policyEntries | ForEach-Object { $_.DisplayName }) -join ', ')
            }
            $shown = Show-ConsentDialog $dialogText
            $approved = (($shown -is [bool]) -and $shown)
        }

        if ($approved) {
            # Grant path: the only place a grant is emitted. Only requested apps, only requested flags.
            $granted = @()
            foreach ($e in $requestedApps) {
                $granted += [ordered]@{
                    bundleId    = $e.BundleId
                    displayName = $e.DisplayName
                    tier        = (Get-GrantTier $e.ProposedTier)
                }
            }
            $response = [ordered]@{
                granted        = @($granted)
                denied         = @()
                flags          = [ordered]@{
                    clipboard_read    = [bool]($flagReq.clipboard_read)
                    clipboard_write   = [bool]($flagReq.clipboard_write)
                    system_key_combos = [bool]($flagReq.system_key_combos)
                }
                userConsented  = $true
                teachModeActive = $false
            }
        }
        else {
            # Deny path: nothing granted. Requested apps are reported as denied.
            $deniedReason = 'user_denied'
            if ($requestedApps.Count -eq 0) { $deniedReason = 'not_requested' }
            elseif ($DryRun) { $deniedReason = 'dry_run' }
            $denied = @()
            foreach ($e in $requestedApps) {
                $denied += [ordered]@{ bundleId = $e.BundleId; displayName = $e.DisplayName; reason = $deniedReason }
            }
            $response = [ordered]@{
                granted        = @()
                denied         = @($denied)
                flags          = [ordered]@{ clipboard_read = $false; clipboard_write = $false; system_key_combos = $false }
                userConsented  = $false
                teachModeActive = $false
            }
        }

        $json = $response | ConvertTo-Json -Depth 6 -Compress
        Write-StdoutText $json
    }
    catch {
        $errMessage = $_.Exception.Message
        Write-Diag ('consent helper denied request: ' + $errMessage)
        if (-not $script:Emitted) {
            # Deny, but say why and list what was requested so the model and user can see it.
            # Built without ConvertTo-Json on the request so a failure there cannot recurse.
            $errDenied = @()
            try {
                foreach ($e in $requestedApps) {
                    $errDenied += [ordered]@{ bundleId = $e.BundleId; displayName = $e.DisplayName; reason = 'permission_script_error' }
                }
                $errResponse = [ordered]@{
                    granted         = @()
                    denied          = @($errDenied)
                    flags           = [ordered]@{ clipboard_read = $false; clipboard_write = $false; system_key_combos = $false }
                    userConsented  = $false
                    teachModeActive = $false
                    reason          = 'permission_script_error'
                    error           = $errMessage
                }
                Write-StdoutText ($errResponse | ConvertTo-Json -Depth 6 -Compress)
            }
            catch {
                Write-StdoutText $FallbackDenyJson
            }
        }
    }
}

Invoke-Main
exit 0

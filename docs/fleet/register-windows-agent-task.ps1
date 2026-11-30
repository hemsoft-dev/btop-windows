<#
.SYNOPSIS
    Registers or removes an unprivileged per-user Windows Scheduled Task that
    starts the read-only btop.exe Tailscale Fleet Agent at user logon.

.DESCRIPTION
    Runs completely under the current user account (RunLevel Limited, no UAC or
    Administrator privileges). Uses Windows 11 conhost.exe --headless so the
    Agent runs without opening a visible console window.

    To allow peer Tailscale hosts to reach TCP port 9127 through Windows
    Defender Firewall, run the documented Administrator New-NetFirewallRule
    command once (see docs/fleet/README.md).

.EXAMPLE
    .\docs\fleet\register-windows-agent-task.ps1

.EXAMPLE
    .\docs\fleet\register-windows-agent-task.ps1 -StartNow

.EXAMPLE
    .\docs\fleet\register-windows-agent-task.ps1 -Unregister
#>
[CmdletBinding()]
param(
    [string]$BtopPath = (Join-Path $env:LOCALAPPDATA 'Programs\btop\btop.exe'),
    [ValidateRange(1, 65535)]
    [int]$Port = 9127,
    [ValidateRange(1, 60)]
    [int]$Interval = 5,
    [ValidateRange(1, 60)]
    [int]$Retention = 10,
    [string]$TaskName = 'btop-windows-fleet-agent',
    [switch]$StartNow,
    [switch]$Unregister
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if ([string]::IsNullOrWhiteSpace($TaskName) -or $TaskName -match '[\\/:*?"<>|\r\n]') {
    throw "Invalid TaskName '$TaskName'."
}

function Get-TaskRegisteredAgentSpec {
    param($ScheduledTask)
    if ($null -eq $ScheduledTask -or $null -eq $ScheduledTask.Actions) {
        return $null
    }
    foreach ($act in $ScheduledTask.Actions) {
        $argsText = [string]$act.Arguments
        if ($argsText -match '^--headless\s+"([^"]+)"\s+(agent\s+.+)$') {
            return @{
                ExePath   = $Matches[1].Trim()
                AgentArgs = $Matches[2].Trim()
            }
        }
    }
    return $null
}

function Get-TaskManagedAgentProcesses {
    param($ScheduledTask)
    $spec = Get-TaskRegisteredAgentSpec -ScheduledTask $ScheduledTask
    if ($null -eq $spec) {
        return ,@()
    }
    $exePattern = [regex]::Escape($spec.ExePath)
    $argsPattern = [regex]::Escape($spec.AgentArgs)
    $exactCmdPattern = "(?i)^`"?$exePattern`"?\s+$argsPattern\s*$"

    $procs = Get-CimInstance -ClassName Win32_Process -Filter "Name = 'btop.exe'" -ErrorAction SilentlyContinue
    $agentProcs = [System.Collections.Generic.List[object]]::new()
    foreach ($proc in $procs) {
        $exe = [string]$proc.ExecutablePath
        if (-not [string]::Equals($exe, $spec.ExePath, [System.StringComparison]::OrdinalIgnoreCase)) {
            continue
        }
        $cmd = [string]$proc.CommandLine
        if ($cmd -notmatch $exactCmdPattern) {
            continue
        }
        try {
            $owner = Invoke-CimMethod -InputObject $proc -MethodName GetOwner -ErrorAction Stop
            if ($owner.ReturnValue -ne 0 -or
                -not [string]::Equals($owner.User, $env:USERNAME, [System.StringComparison]::OrdinalIgnoreCase) -or
                (-not [string]::IsNullOrWhiteSpace($env:USERDOMAIN) -and
                 -not [string]::Equals($owner.Domain, $env:USERDOMAIN, [System.StringComparison]::OrdinalIgnoreCase))) {
                continue
            }
        } catch {
            continue
        }
        $agentProcs.Add($proc)
    }
    return ,$agentProcs.ToArray()
}

function Stop-TaskManagedAgentProcesses {
    param($ScheduledTask)
    $procs = Get-TaskManagedAgentProcesses -ScheduledTask $ScheduledTask
    $stopped = 0
    foreach ($proc in $procs) {
        try {
            $liveProc = [System.Diagnostics.Process]::GetProcessById([int]$proc.ProcessId)
            # Guard against PID reuse by comparing CIM CreationDate against live StartTime.
            if ($null -ne $proc.CreationDate) {
                $delta = [Math]::Abs(($liveProc.StartTime - [datetime]$proc.CreationDate).TotalSeconds)
                if ($delta -gt 2.0) {
                    continue
                }
            }
            $liveProc.Kill()
            $stopped++
        } catch {
            continue
        }
    }
    return $stopped
}

if ($Unregister) {
    $existing = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    if ($null -eq $existing) {
        Write-Host "Scheduled Task '$TaskName' is not registered."
        return
    }
    Stop-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    $stoppedCount = Stop-TaskManagedAgentProcesses -ScheduledTask $existing
    Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false
    Write-Host "Unregistered Scheduled Task '$TaskName'."
    if ($stoppedCount -gt 0) {
        Write-Host "Stopped $stoppedCount task-managed btop.exe agent process(es)."
    }
    return
}

if ([string]::IsNullOrWhiteSpace($BtopPath) -or $BtopPath -match '["\r\n]') {
    throw "Invalid BtopPath '$BtopPath'."
}
if (-not (Test-Path -LiteralPath $BtopPath -PathType Leaf)) {
    throw "btop.exe not found at '$BtopPath'. Install btop-windows first or pass -BtopPath."
}

$resolvedBtop = (Resolve-Path -LiteralPath $BtopPath).Path
$conhostPath = Join-Path $env:SystemRoot 'System32\conhost.exe'
$taskArgs = "--headless `"$resolvedBtop`" agent --port $Port --interval $Interval --retention $Retention"
$userId = if (-not [string]::IsNullOrWhiteSpace($env:USERDOMAIN)) {
    "$env:USERDOMAIN\$env:USERNAME"
} else {
    $env:USERNAME
}

$action = New-ScheduledTaskAction -Execute $conhostPath -Argument $taskArgs
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $userId
$principal = New-ScheduledTaskPrincipal -UserId $userId -LogonType Interactive -RunLevel Limited
$settings = New-ScheduledTaskSettingsSet `
    -AllowStartIfOnBatteries `
    -DontStopIfGoingOnBatteries `
    -MultipleInstances IgnoreNew `
    -ExecutionTimeLimit (New-TimeSpan -Seconds 0) `
    -RestartCount 5 `
    -RestartInterval (New-TimeSpan -Minutes 1)

$existingTask = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
$wasRunning = ($null -ne $existingTask) -and (
    ($existingTask.State -eq 'Running') -or
    ((Get-TaskManagedAgentProcesses -ScheduledTask $existingTask).Count -gt 0)
)

Register-ScheduledTask `
    -TaskName $TaskName `
    -Action $action `
    -Trigger $trigger `
    -Principal $principal `
    -Settings $settings `
    -Description 'Unprivileged read-only btop.exe Tailscale Fleet Agent' `
    -Force | Out-Null

Write-Host "Registered user Scheduled Task '$TaskName' for $userId ($resolvedBtop, TCP port $Port)."

if ($StartNow) {
    if ($null -ne $existingTask) {
        Stop-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
        $stoppedCount = Stop-TaskManagedAgentProcesses -ScheduledTask $existingTask
        if ($stoppedCount -gt 0) {
            Start-Sleep -Milliseconds 300
        }
    }
    Start-ScheduledTask -TaskName $TaskName
    Write-Host "Started Scheduled Task '$TaskName' with updated settings."
} elseif ($wasRunning) {
    Write-Host "Note: Scheduled Task '$TaskName' is still running with its previous settings; re-run with -StartNow to restart it."
}

$singleQuotedBtop = $resolvedBtop.Replace("'", "''")
Write-Host ''
Write-Host 'If other Tailscale hosts cannot reach TCP port' $Port 'on Windows, run this once in an elevated PowerShell prompt:'
Write-Host "  New-NetFirewallRule -DisplayName 'btop Fleet Agent (Tailscale)' -Direction Inbound -Action Allow -Protocol TCP -LocalPort $Port -Program '$singleQuotedBtop' -InterfaceAlias 'Tailscale' -LocalAddress '100.64.0.0/10','fd7a:115c:a1e0::/48' -RemoteAddress '100.64.0.0/10','fd7a:115c:a1e0::/48' -Profile Any"

# Turnkey Administrator verification script for native Windows SCM Session-0 Service + Session-1 Relay.
#
# Run ONCE from an elevated Administrator PowerShell prompt:
#   powershell -ExecutionPolicy Bypass -File E:\taskgov-rs\tools\verify_scm_session0.ps1
#
# Installs a temporary Windows Service (`TaskGovRSScmVerify`), starts it under SCM LocalSystem
# (Session 0), launches the Session-1 `SetWinEventHook` foreground relay to verify live cross-session
# foreground identity propagation (`pid + creation_time_100ns`), then cleanly stops & uninstalls it.
param(
    [string]$ServiceName = "TaskGovRSScmVerify",
    [string]$BinPath = "target/release-fast/wtm.exe"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator
)
if (-not $isAdmin) {
    Write-Error "Administrator privileges are required to register/start a Windows SCM service. Re-run this script from an elevated PowerShell prompt."
    exit 1
}

if (-not (Test-Path $BinPath)) {
    throw "Release binary not found at '$BinPath'. Run tools/verify.ps1 first."
}

$absBin = (Resolve-Path $BinPath).Path
$relayProc = $null

try {
    Write-Host "[1/5] Installing Windows Service '$ServiceName'..." -ForegroundColor Cyan
    & $absBin service install --service-name $ServiceName
    if ($LASTEXITCODE -ne 0) { throw "service install failed ($LASTEXITCODE)" }

    Write-Host "[2/5] Starting Windows Service under SCM (Session 0)..." -ForegroundColor Cyan
    sc.exe start $ServiceName | Out-Null
    $running = $false
    $scmPid = $null
    for ($i = 0; $i -lt 30; $i++) {
        Start-Sleep -Milliseconds 300
        $st = (& $absBin service status --service-name $ServiceName --json | ConvertFrom-Json)
        if ($st.scm_state -eq "Running" -and $st.ipc_reachable -eq $true) {
            $running = $true
            $scmPid = $st.scm_pid
            $sessionId = (Get-Process -Id $scmPid).SessionId
            Write-Host "  SCM State: Running (PID=$scmPid, SessionId=$sessionId) | Named Pipe: ONLINE" -ForegroundColor Green
            if ($sessionId -ne 0) {
                throw "Expected Session 0 for SCM service, got SessionId=$sessionId."
            }
            break
        }
    }
    if (-not $running) { throw "Service did not reach Running + IPC ONLINE within timeout." }

    Write-Host "[3/5] Starting Session-1 Foreground Relay -> Session-0 Service..." -ForegroundColor Cyan
    $relayProc = Start-Process -FilePath $absBin -ArgumentList @("service", "relay") -PassThru -WindowStyle Hidden
    Start-Sleep -Seconds 3
    if ($relayProc.HasExited) {
        throw "Session-1 foreground relay exited prematurely (exit=$($relayProc.ExitCode))."
    }

    Write-Host "[4/5] Querying live Session-0 status, conformal latency & foreground propagation..." -ForegroundColor Cyan
    $live = (& $absBin service query --cmd status | ConvertFrom-Json)
    Write-Host ("  tick_count={0} | dry_run={1} | foreground_pid={2} | gpu={3} | self_rss_mib={4:F2}" -f `
        $live.tick_count, $live.dry_run, $live.sample.foreground_pid, $live.sample.gpu_percent, `
        ($live.sample.self_kpi.rss_bytes / 1MB)) -ForegroundColor Green

    if (-not $live.ok -or $live.tick_count -lt 1) {
        throw "Session-0 service returned invalid status payload."
    }
    if ($null -eq $live.sample.foreground_pid -or $live.sample.foreground_pid -le 0) {
        throw "Session-1 -> Session-0 foreground_pid propagation failed (foreground_pid=$($live.sample.foreground_pid)). Ensure an unlocked interactive desktop window is focused."
    }
    Write-Host "[PASS] Native Windows SCM Session-0 + Session-1 Relay verification succeeded." -ForegroundColor Green
}
finally {
    Write-Host "[5/5] Cleaning up relay and uninstalling temporary service '$ServiceName'..." -ForegroundColor Cyan
    if ($relayProc -and -not $relayProc.HasExited) { $relayProc.Kill() }
    $prevPref = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    sc.exe stop $ServiceName *> $null
    for ($w = 0; $w -lt 25; $w++) {
        Start-Sleep -Milliseconds 400
        $stStop = (& $absBin service status --service-name $ServiceName --json 2>$null | ConvertFrom-Json)
        if ($stStop -and $stStop.scm_state -eq "Stopped") { break }
    }
    & $absBin service uninstall --service-name $ServiceName *> $null
    $ErrorActionPreference = $prevPref
}

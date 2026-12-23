# Combined `UI + Service` Concurrent GPU-ON Soak KPI Verification for TaskGov-RS.
#
# Measures external Windows Kernel `Get-Process` CPU%, Peak RSS (MiB), Handle delta, and
# Win32 GDI object delta simultaneously across:
#   Phase 1: `wtm service run --console` (GPU PDH ON) + `wtm tui` (Service IPC thin client)
#   Phase 2: `wtm service run --console` (GPU PDH ON) + `wtm gui` (Native Win32 GDI thin client)
# Includes a live 16-thread CPU burst midway to verify dynamic stability & zero post-burst leaks.
param(
    [int]$PhaseDurationSecs = 120,
    [int]$WarmupSecs = 6,
    [string]$OutJson = "docs/soak_ui_service_results.json",
    [string]$BinPath = "target/release-fast/wtm.exe"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

if (-not (Test-Path $BinPath)) {
    throw "Compiled release-fast binary not found at '$BinPath'. Run tools/verify.ps1 first."
}

$logicalCpus = [Environment]::ProcessorCount

function Run-SoakPhase {
    param(
        [string]$PhaseName,
        [string]$UiSubcommand,
        [int]$DurationSecs,
        [int]$WarmupSecs
    )

    $pipe = "\\.\pipe\taskgov-soak-$PID-$PhaseName"
    $totalTicks = $DurationSecs + $WarmupSecs + 4
    $svcOut = Join-Path $env:TEMP "taskgov_soak_${PhaseName}_svc.out"
    $svcErr = Join-Path $env:TEMP "taskgov_soak_${PhaseName}_svc.err"
    $uiOut  = Join-Path $env:TEMP "taskgov_soak_${PhaseName}_ui.out"
    $uiErr  = Join-Path $env:TEMP "taskgov_soak_${PhaseName}_ui.err"
    Remove-Item $svcOut,$svcErr,$uiOut,$uiErr -ErrorAction SilentlyContinue

    Write-Host "`n=== Soak Phase: $PhaseName (GPU PDH ON, warmup=${WarmupSecs}s + measure=${DurationSecs}s) ===" -ForegroundColor Cyan

    $svcProc = Start-Process -FilePath $BinPath `
        -ArgumentList @("service", "run", "--console", "--interval-ms", "1000", "--pipe", $pipe) `
        -PassThru -WindowStyle Hidden `
        -RedirectStandardOutput $svcOut -RedirectStandardError $svcErr

    $uiProc = $null
    try {
        $online = $false
        for ($i = 0; $i -lt 40; $i++) {
            Start-Sleep -Milliseconds 200
            $prevPref = $ErrorActionPreference
            $ErrorActionPreference = "Continue"
            & $BinPath service query --cmd ping --pipe $pipe *> $null
            $rc = $LASTEXITCODE
            $ErrorActionPreference = $prevPref
            if ($rc -eq 0) { $online = $true; break }
        }
        if (-not $online) {
            throw "Service daemon failed to bind Named Pipe '$pipe'."
        }

        $uiProc = Start-Process -FilePath $BinPath `
            -ArgumentList @($UiSubcommand, "--pipe", $pipe, "--interval-ms", "1000", "--headless-ticks", "$totalTicks") `
            -PassThru -WindowStyle Hidden `
            -RedirectStandardOutput $uiOut -RedirectStandardError $uiErr

        Start-Sleep -Seconds $WarmupSecs

        $svc0 = Get-Process -Id $svcProc.Id
        $ui0  = Get-Process -Id $uiProc.Id
        $t0   = [DateTime]::UtcNow

        $svcCpu0 = [double]$svc0.CPU
        $uiCpu0  = [double]$ui0.CPU
        $svcH0   = [int]$svc0.HandleCount
        $uiH0    = [int]$ui0.HandleCount
        $svcTypes0 = (& $BinPath inspect $svcProc.Id --handles --json | ConvertFrom-Json).handles.by_type

        $svcPeakRss = [double]$svc0.PeakWorkingSet64
        $uiPeakRss  = [double]$ui0.PeakWorkingSet64
        $burstDone  = $false
        $burstAt    = [int]([Math]::Floor($DurationSecs / 2))
        $svcHMid    = $svcH0

        while (([DateTime]::UtcNow - $t0).TotalSeconds -lt $DurationSecs) {
            Start-Sleep -Seconds 3
            if (-not $burstDone -and (([DateTime]::UtcNow - $t0).TotalSeconds -ge $burstAt)) {
                $burstDone = $true
                Write-Host "  [$PhaseName] Injecting midway 16-thread 4s CPU burst..." -ForegroundColor Yellow
                & $BinPath __stress-worker --threads 16 --duration-secs 4 --l3-mib 2 *> $null
                Start-Sleep -Seconds 2
                $svcHMid = [int](Get-Process -Id $svcProc.Id -ErrorAction Stop).HandleCount
            }
            $sNow = Get-Process -Id $svcProc.Id -ErrorAction Stop
            $uNow = Get-Process -Id $uiProc.Id  -ErrorAction Stop
            if ($sNow.PeakWorkingSet64 -gt $svcPeakRss) { $svcPeakRss = [double]$sNow.PeakWorkingSet64 }
            if ($uNow.PeakWorkingSet64 -gt $uiPeakRss)  { $uiPeakRss  = [double]$uNow.PeakWorkingSet64 }
        }

        $svc1 = Get-Process -Id $svcProc.Id
        $ui1  = Get-Process -Id $uiProc.Id
        $t1   = [DateTime]::UtcNow
        $svcTypes1 = (& $BinPath inspect $svcProc.Id --handles --json | ConvertFrom-Json).handles.by_type

        # Verify strictly zero leak across all application-owned kernel object types
        # (File, Process, Mutant, Key, PcwObject, ALPC Port, IoCompletion, Semaphore).
        $appTypes = @("File", "Process", "Mutant", "Key", "PcwObject", "ALPC Port", "IoCompletion", "Semaphore")
        $appTypeDiffs = [ordered]@{}
        $appHandleLeak = 0
        foreach ($tp in $appTypes) {
            $c0 = ($svcTypes0 | Where-Object { $_.type_name -eq $tp } | Select-Object -First 1).count
            $c1 = ($svcTypes1 | Where-Object { $_.type_name -eq $tp } | Select-Object -First 1).count
            if ($null -eq $c0) { $c0 = 0 }
            if ($null -eq $c1) { $c1 = 0 }
            $d = [int]$c1 - [int]$c0
            $appTypeDiffs[$tp] = $d
            if ($d -gt 0) { $appHandleLeak += $d }
        }

        $statusRaw = & $BinPath service query --cmd status --pipe $pipe 2>$null
        $statusObj = $null
        if ($LASTEXITCODE -eq 0 -and $statusRaw) {
            $statusObj = $statusRaw | ConvertFrom-Json
        }

        $elapsed = ($t1 - $t0).TotalSeconds
        $svcCpuPct = (([double]$svc1.CPU - $svcCpu0) / ($elapsed * $logicalCpus)) * 100.0
        $uiCpuPct  = (([double]$ui1.CPU  - $uiCpu0)  / ($elapsed * $logicalCpus)) * 100.0
        $combCpu   = $svcCpuPct + $uiCpuPct

        if ($svc1.PeakWorkingSet64 -gt $svcPeakRss) { $svcPeakRss = [double]$svc1.PeakWorkingSet64 }
        if ($ui1.PeakWorkingSet64  -gt $uiPeakRss)  { $uiPeakRss  = [double]$ui1.PeakWorkingSet64 }

        $svcPeakMib  = [Math]::Round($svcPeakRss / 1MB, 2)
        $uiPeakMib   = [Math]::Round($uiPeakRss  / 1MB, 2)
        $combPeakMib = [Math]::Round($svcPeakMib + $uiPeakMib, 2)
        $svcH1 = [int]$svc1.HandleCount
        $uiH1  = [int]$ui1.HandleCount

        $null = $uiProc.WaitForExit(15000)
        if (-not $uiProc.HasExited) { $uiProc.Kill() }
        $prevPref = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        & $BinPath service query --cmd stop --pipe $pipe *> $null
        $ErrorActionPreference = $prevPref
        $null = $svcProc.WaitForExit(5000)

        $uiStdoutText = if (Test-Path $uiOut) { (Get-Content $uiOut -Raw).Trim() } else { "" }
        $uiMode = if ($uiStdoutText -match "mode=(\S+)") { $Matches[1] } else { "unknown" }
        $gdiStart = $null
        $gdiEnd   = $null
        if ($uiStdoutText -match "gdi_start=(\d+)\s+gdi_end=(\d+)") {
            $gdiStart = [int]$Matches[1]
            $gdiEnd   = [int]$Matches[2]
        }

        $result = [ordered]@{
            phase                      = $PhaseName
            ui_subcommand              = $UiSubcommand
            ui_attached_mode           = $uiMode
            gpu_pdh_enabled            = $true
            elapsed_secs               = [Math]::Round($elapsed, 2)
            logical_cpus               = $logicalCpus
            midway_cpu_burst           = $burstDone
            service_cpu_percent        = [Math]::Round($svcCpuPct, 3)
            ui_cpu_percent             = [Math]::Round($uiCpuPct, 3)
            combined_cpu_percent       = [Math]::Round($combCpu, 3)
            service_peak_rss_mib       = $svcPeakMib
            ui_peak_rss_mib            = $uiPeakMib
            combined_peak_rss_mib      = $combPeakMib
            service_handles_start      = $svcH0
            service_handles_mid        = $svcHMid
            service_handles_end        = $svcH1
            service_handles_delta      = ($svcH1 - $svcH0)
            service_second_half_delta  = ($svcH1 - $svcHMid)
            service_app_handle_leak    = $appHandleLeak
            service_app_handle_diffs   = $appTypeDiffs
            ui_handles_start           = $uiH0
            ui_handles_end             = $uiH1
            ui_handles_delta           = ($uiH1 - $uiH0)
            gdi_objects_start          = $gdiStart
            gdi_objects_end            = $gdiEnd
            gdi_objects_delta          = if ($null -ne $gdiStart -and $null -ne $gdiEnd) { $gdiEnd - $gdiStart } else { $null }
            service_ticks_observed     = if ($statusObj) { $statusObj.tick_count } else { $null }
            gpu_percent_observed       = if ($statusObj -and $statusObj.sample) { $statusObj.sample.gpu_percent } else { $null }
            pass_combined_cpu_lt_1pct  = ($combCpu -lt 1.0)
            pass_combined_rss_lt_35mib = ($combPeakMib -lt 35.0)
            pass_service_zero_leak     = ($appHandleLeak -eq 0 -and ($svcH1 - $svcHMid) -le 1)
            pass_ui_zero_leak          = (($uiH1 - $uiH0) -le 0)
            pass_gdi_zero_leak         = if ($UiSubcommand -eq "gui") {
                ($null -ne $gdiStart -and $null -ne $gdiEnd -and ($gdiEnd - $gdiStart) -le 0)
            } else {
                $true
            }
            pass_service_ipc_attached  = ($uiMode -eq "service_ipc")
            pass_gpu_telemetry_live    = ($null -ne $statusObj -and $null -ne $statusObj.sample -and $null -ne $statusObj.sample.gpu_percent -and $statusObj.tick_count -gt 0)
        }

        Write-Host ("  [{0}] mode={1} | CPU: Svc={2:F3}% + UI={3:F3}% = {4:F3}% (<1%: {5}) | PeakRSS: Svc={6:F2} + UI={7:F2} = {8:F2} MiB (<35M: {9}) | Handles: Svc {10}->{11} ({12:+#;-#;0}), UI {13}->{14} ({15:+#;-#;0})" -f `
            $PhaseName, $uiMode, $result.service_cpu_percent, $result.ui_cpu_percent, $result.combined_cpu_percent, `
            $result.pass_combined_cpu_lt_1pct, $svcPeakMib, $uiPeakMib, $combPeakMib, $result.pass_combined_rss_lt_35mib, `
            $svcH0, $svcH1, ($svcH1 - $svcH0), $uiH0, $uiH1, ($uiH1 - $uiH0)) -ForegroundColor Green

        return $result
    }
    finally {
        if ($uiProc -and -not $uiProc.HasExited) { $uiProc.Kill() }
        if ($svcProc -and -not $svcProc.HasExited) {
            $prevPref = $ErrorActionPreference
            $ErrorActionPreference = "Continue"
            & $BinPath service query --cmd stop --pipe $pipe *> $null
            $ErrorActionPreference = $prevPref
            if (-not $svcProc.WaitForExit(3000)) { $svcProc.Kill() }
        }
        Remove-Item $svcOut,$svcErr,$uiOut,$uiErr -ErrorAction SilentlyContinue
    }
}

$p1 = Run-SoakPhase -PhaseName "service_plus_tui_gpu_on" -UiSubcommand "tui" -DurationSecs $PhaseDurationSecs -WarmupSecs $WarmupSecs
Start-Sleep -Seconds 2
$p2 = Run-SoakPhase -PhaseName "service_plus_gui_gpu_on" -UiSubcommand "gui" -DurationSecs $PhaseDurationSecs -WarmupSecs $WarmupSecs

$report = [ordered]@{
    timestamp_utc    = [DateTime]::UtcNow.ToString("o")
    binary           = $BinPath
    phase_duration_s = $PhaseDurationSecs
    warmup_s         = $WarmupSecs
    logical_cpus     = $logicalCpus
    phases           = @($p1, $p2)
    all_kpi_passed   = ($p1.pass_combined_cpu_lt_1pct -and $p1.pass_combined_rss_lt_35mib -and $p1.pass_service_zero_leak -and $p1.pass_ui_zero_leak -and $p1.pass_service_ipc_attached -and $p1.pass_gpu_telemetry_live -and
                        $p2.pass_combined_cpu_lt_1pct -and $p2.pass_combined_rss_lt_35mib -and $p2.pass_service_zero_leak -and $p2.pass_ui_zero_leak -and $p2.pass_gdi_zero_leak -and $p2.pass_service_ipc_attached -and $p2.pass_gpu_telemetry_live)
}

$outDir = Split-Path -Parent $OutJson
if ($outDir -and -not (Test-Path $outDir)) { New-Item -ItemType Directory -Path $outDir | Out-Null }
$report | ConvertTo-Json -Depth 6 | Set-Content -Path $OutJson -Encoding UTF8
Write-Host "`nSaved combined UI+Service GPU-ON soak artifact to '$OutJson' (ALL_PASS=$($report.all_kpi_passed))" -ForegroundColor Cyan

if (-not $report.all_kpi_passed) { exit 1 }

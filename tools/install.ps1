<#
.SYNOPSIS
    Fast one-line Windows installer for TaskGov (`wtm.exe` + zero-console `taskgov-service.exe`).
.DESCRIPTION
    Installs TaskGov into `%LOCALAPPDATA%\TaskGov\bin` with zero checkboxes and zero VBScript:
    acquires `wtm.exe` and `TaskGovSetup.exe` (local or HTTPS GitHub Releases verified against
    SHA256SUMS.txt), gracefully stops any running service, performs transactional binary swaps,
    updates User PATH preserving REG_EXPAND_SZ, registers `TaskGov-Service` logon Scheduled Task
    with quoted executable/arguments, creates Desktop & Start Menu shortcuts, registers Windows
    Installed Apps (`wtm uninstall --install-dir ...`), verifies Named Pipe IPC readiness, and
    opens the native desktop UI into the 2-step Welcome sheet.
.EXAMPLE
    irm https://raw.githubusercontent.com/linhlinhlin/taskgov-rs/main/tools/install.ps1 | iex
.EXAMPLE
    .\tools\install.ps1 -LocalBin .\target\release\wtm.exe -LocalSetupBin .\target\release\TaskGovSetup.exe
#>
param(
    [string]$Repo = "linhlinhlin/taskgov-rs",
    [string]$DownloadUrl = "",
    [string]$SetupDownloadUrl = "",
    [string]$ChecksumsUrl = "",
    [string]$ExpectedWtmSha256 = "",
    [string]$ExpectedSetupSha256 = "",
    [string]$LocalBin = "",
    [string]$LocalSetupBin = "",
    [string]$InstallDir = "",
    [string]$Pipe = "\\.\pipe\taskgov-rs-v1",
    [switch]$NoLaunch
)

$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)

function Assert-LocalPipeName {
    param([string]$Value)
    if (-not $Value.StartsWith("\\.\pipe\") -or $Value.Length -le 9 -or $Value.Length -gt 256) {
        throw "Invalid -Pipe endpoint: must start with \\.\pipe\ (local machine only)."
    }
    $suffix = $Value.Substring(9)
    if ($suffix.Contains("..") -or $suffix -match '["''/\\<>|?*\x00-\x1F]') {
        throw "Invalid characters in -Pipe endpoint name."
    }
}

function Assert-HttpsUrl {
    param([string]$Url)
    $uri = [Uri]$Url
    if ($uri.Scheme -ne "https") {
        throw "Only https:// download URLs are permitted: $Url"
    }
}

function Quote-Win32Arg {
    param([string]$Arg)
    $sb = New-Object System.Text.StringBuilder
    [void]$sb.Append('"')
    $bs = 0
    foreach ($ch in $Arg.ToCharArray()) {
        if ($ch -eq '\') {
            $bs++
        } elseif ($ch -eq '"') {
            [void]$sb.Append('\', ($bs * 2 + 1))
            [void]$sb.Append('"')
            $bs = 0
        } else {
            if ($bs -gt 0) { [void]$sb.Append('\', $bs); $bs = 0 }
            [void]$sb.Append($ch)
        }
    }
    if ($bs -gt 0) { [void]$sb.Append('\', ($bs * 2)) }
    [void]$sb.Append('"')
    return $sb.ToString()
}

function Normalize-DirPath {
    param([string]$Dir)
    $trimmed = $Dir.TrimEnd('\', '/')
    if ($trimmed.Length -eq 2 -and $trimmed[1] -eq ':') { return "$trimmed\" }
    return $trimmed
}

function Resolve-ExpectedSha256 {
    param([string]$Explicit, [string]$SumsText, [string]$Url)
    if (-not [string]::IsNullOrWhiteSpace($Explicit)) {
        $clean = $Explicit.Trim().ToLowerInvariant()
        if ($clean -notmatch '^[0-9a-f]{64}$') { throw "Invalid SHA-256 digest: $Explicit" }
        return $clean
    }
    $targetName = ($Url -split '\?')[0].Split('/')[-1]
    $body = $SumsText.TrimStart([char]0xFEFF)
    foreach ($line in ($body -split "`r?`n")) {
        $t = $line.Trim()
        if ([string]::IsNullOrWhiteSpace($t) -or $t.StartsWith("#")) { continue }
        if ($t -match '^([0-9a-fA-F]{64})\s+\*?(.+)$') {
            $fileName = [System.IO.Path]::GetFileName($Matches[2].Trim())
            if ($fileName -ieq $targetName) { return $Matches[1].ToLowerInvariant() }
        }
    }
    throw "SHA256SUMS.txt did not contain a verified digest for $targetName"
}

Assert-LocalPipeName -Value $Pipe

if ([string]::IsNullOrWhiteSpace($InstallDir)) {
    $InstallDir = Join-Path $env:LOCALAPPDATA "TaskGov"
}
$InstallDir = Normalize-DirPath -Dir $InstallDir
$BinDir = Join-Path $InstallDir "bin"
$BinPrefix = $BinDir.TrimEnd('\') + '\'
$LogDir = Join-Path $InstallDir "logs"
$WtmPath = Join-Path $BinDir "wtm.exe"
$SvcPath = Join-Path $BinDir "taskgov-service.exe"
$CfgPath = Join-Path $InstallDir "taskgov.toml"

New-Item -ItemType Directory -Force -Path $BinDir, $LogDir | Out-Null

Write-Host ""
Write-Host "TaskGov Fast Installer (Windows)" -ForegroundColor Cyan
Write-Host "  Install folder : $InstallDir"
Write-Host "  Local IPC pipe : $Pipe"
Write-Host ""

# 1. Gracefully stop running TaskGov service first (so ServiceRestoreGuard restores OS state)
if (Test-Path -LiteralPath $WtmPath) {
    $prevPref = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    & $WtmPath service query --cmd stop --pipe $Pipe 2>$null | Out-Null
    $ErrorActionPreference = $prevPref
    Start-Sleep -Milliseconds 450
}
Stop-ScheduledTask -TaskName "TaskGov-Service" -ErrorAction SilentlyContinue
Get-CimInstance Win32_Process -Filter "Name='taskgov-service.exe' OR Name='wtm.exe'" -ErrorAction SilentlyContinue |
    Where-Object {
        -not [string]::IsNullOrWhiteSpace($_.ExecutablePath) -and
        $_.ExecutablePath.StartsWith($BinPrefix, [System.StringComparison]::OrdinalIgnoreCase)
    } |
    ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
Start-Sleep -Milliseconds 350

# 2. Acquire & SHA-256 verify `wtm.exe` and `TaskGovSetup.exe`
if ([string]::IsNullOrWhiteSpace($DownloadUrl)) {
    $DownloadUrl = "https://github.com/$Repo/releases/latest/download/wtm-windows-x86_64.exe"
}
if ([string]::IsNullOrWhiteSpace($SetupDownloadUrl)) {
    $SetupDownloadUrl = "https://github.com/$Repo/releases/latest/download/TaskGovSetup.exe"
}
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$sumsText = ""
$needsWtmSums = [string]::IsNullOrWhiteSpace($LocalBin) -and [string]::IsNullOrWhiteSpace($ExpectedWtmSha256)
$needsSetupSums = [string]::IsNullOrWhiteSpace($LocalSetupBin) -and [string]::IsNullOrWhiteSpace($ExpectedSetupSha256)
if ($needsWtmSums -or $needsSetupSums) {
    if ([string]::IsNullOrWhiteSpace($ChecksumsUrl)) {
        $srcUrl = if ($needsWtmSums) { $DownloadUrl } else { $SetupDownloadUrl }
        $base = ($srcUrl -split '\?')[0]
        $ChecksumsUrl = $base.Substring(0, $base.LastIndexOf('/')) + "/SHA256SUMS.txt"
    }
    Assert-HttpsUrl -Url $ChecksumsUrl
    $sumsResp = Invoke-WebRequest -Uri $ChecksumsUrl -UseBasicParsing
    if ($sumsResp.BaseResponse -and $sumsResp.BaseResponse.ResponseUri -and $sumsResp.BaseResponse.ResponseUri.Scheme -ne "https") {
        throw "Redirected SHA256SUMS.txt URL must remain https://."
    }
    $sumsText = if ($sumsResp.Content -is [byte[]]) {
        if ($sumsResp.Content.Length -gt 1048576) { throw "SHA256SUMS.txt exceeds 1 MiB limit." }
        [System.Text.Encoding]::UTF8.GetString($sumsResp.Content)
    } else {
        $s = [string]$sumsResp.Content
        if ($s.Length -gt 1048576) { throw "SHA256SUMS.txt exceeds 1 MiB limit." }
        $s
    }
}

function Install-AtomicBinary {
    param(
        [string]$SourceFile,
        [string]$Url,
        [string]$ExpectedSha,
        [string]$SumsContent,
        [string]$DestPath,
        [string]$BackupName,
        [int]$MinBytes
    )
    $tmp = "$DestPath.tmp"
    if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue }

    if (-not [string]::IsNullOrWhiteSpace($SourceFile)) {
        if (-not (Test-Path -LiteralPath $SourceFile)) { throw "Local binary not found: $SourceFile" }
        Copy-Item -LiteralPath $SourceFile -Destination $tmp -Force
        if (-not [string]::IsNullOrWhiteSpace($ExpectedSha)) {
            $got = (Get-FileHash -Algorithm SHA256 -LiteralPath $tmp).Hash.ToLowerInvariant()
            if ($got -ne $ExpectedSha.Trim().ToLowerInvariant()) {
                Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
                throw "Local binary SHA-256 mismatch for $DestPath"
            }
        }
    } else {
        Assert-HttpsUrl -Url $Url
        $want = Resolve-ExpectedSha256 -Explicit $ExpectedSha -SumsText $SumsContent -Url $Url
        $req = [System.Net.HttpWebRequest]::Create([Uri]$Url)
        $req.UserAgent = "TaskGovInstallPs1/0.3.0"
        $resp = $req.GetResponse()
        try {
            if ($resp.ResponseUri.Scheme -ne "https") {
                throw "Redirected download URL must remain https://."
            }
            $inStream = $resp.GetResponseStream()
            $outStream = [System.IO.File]::Create($tmp)
            try {
                $inStream.CopyTo($outStream)
            } finally {
                $outStream.Dispose()
                $inStream.Dispose()
            }
        } finally {
            $resp.Dispose()
        }
        $got = (Get-FileHash -Algorithm SHA256 -LiteralPath $tmp).Hash.ToLowerInvariant()
        if ($got -ne $want) {
            Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
            throw "SHA-256 verification failed for $DestPath (expected $want, got $got)"
        }
    }

    if (-not (Test-Path -LiteralPath $tmp) -or (Get-Item -LiteralPath $tmp).Length -lt $MinBytes) {
        Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
        throw "Binary appears missing or truncated at $DestPath"
    }
    $fs = [System.IO.File]::OpenRead($tmp)
    try {
        $b0 = $fs.ReadByte(); $b1 = $fs.ReadByte()
    } finally { $fs.Dispose() }
    if ($b0 -ne 0x4D -or $b1 -ne 0x5A) {
        Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
        throw "File is not a valid Windows executable: $DestPath"
    }

    $movedBackup = $null
    if (Test-Path -LiteralPath $DestPath) {
        $parent = Split-Path -Parent $DestPath
        $old = Join-Path $parent $BackupName
        if (Test-Path -LiteralPath $old) {
            try { Remove-Item -LiteralPath $old -Force -ErrorAction Stop } catch {
                $stamp = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
                $old = Join-Path $parent "$BackupName.$PID.$stamp"
            }
        }
        Move-Item -LiteralPath $DestPath -Destination $old -Force
        $movedBackup = $old
    }
    try {
        Move-Item -LiteralPath $tmp -Destination $DestPath -Force
    } catch {
        if ($null -ne $movedBackup -and (Test-Path -LiteralPath $movedBackup)) {
            Move-Item -LiteralPath $movedBackup -Destination $DestPath -Force -ErrorAction SilentlyContinue
        }
        throw
    }
}

Write-Host "[1/4] Installing and verifying binaries..." -ForegroundColor Yellow
Install-AtomicBinary -SourceFile $LocalBin -Url $DownloadUrl -ExpectedSha $ExpectedWtmSha256 -SumsContent $sumsText -DestPath $WtmPath -BackupName "wtm.old.exe" -MinBytes 500000
Install-AtomicBinary -SourceFile $LocalSetupBin -Url $SetupDownloadUrl -ExpectedSha $ExpectedSetupSha256 -SumsContent $sumsText -DestPath $SvcPath -BackupName "taskgov-service.old.exe" -MinBytes 50000
$wtmMb = [math]::Round((Get-Item -LiteralPath $WtmPath).Length / 1MB, 2)
Write-Host "      wtm.exe verified ($wtmMb MB)" -ForegroundColor Green

if (-not (Test-Path -LiteralPath $CfgPath)) {
    & $WtmPath config init --path $CfgPath | Out-Null
}

# 3. Configure User PATH (preserving REG_EXPAND_SZ), Scheduled Task, Shortcuts & Installed Apps
Write-Host "[2/4] Registering PATH, background service, and desktop shortcuts..." -ForegroundColor Yellow
$envKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Environment", $true)
if ($null -ne $envKey) {
    try {
        $rawPath = $envKey.GetValue("Path", "", [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        $segments = @()
        if (-not [string]::IsNullOrWhiteSpace($rawPath)) {
            $segments = $rawPath -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
        }
        if (-not ($segments | Where-Object { $_.TrimEnd('\') -ieq $BinDir.TrimEnd('\') })) {
            $nextPath = if ($segments.Count -eq 0) { $BinDir } else { ($segments -join ';') + ';' + $BinDir }
            $kind = try { $envKey.GetValueKind("Path") } catch { [Microsoft.Win32.RegistryValueKind]::ExpandString }
            $envKey.SetValue("Path", $nextPath, $kind)
        }
    } finally { $envKey.Dispose() }
    $env:Path = "$env:Path;$BinDir"
}

$qInstall = Quote-Win32Arg -Arg $InstallDir
$qPipe = Quote-Win32Arg -Arg $Pipe
$qWtm = Quote-Win32Arg -Arg $WtmPath
$svcArgs = "--supervise --install-dir $qInstall --pipe $qPipe"
$guiArgs = "--launch-gui --install-dir $qInstall --pipe $qPipe"
$uninstCmd = "$qWtm uninstall --install-dir $qInstall --pipe $qPipe"

$action = New-ScheduledTaskAction -Execute ('"' + $SvcPath + '"') -Argument $svcArgs
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Days 0) -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1)
try {
    Register-ScheduledTask -TaskName "TaskGov-Service" -Action $action -Trigger $trigger -Settings $settings -Force | Out-Null
    Start-ScheduledTask -TaskName "TaskGov-Service"
} catch {
    Start-Process -FilePath $SvcPath -ArgumentList $svcArgs
}

$ws = New-Object -ComObject WScript.Shell
$startMenu = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
$desktopDir = [Environment]::GetFolderPath("Desktop")
foreach ($lnkDir in @($startMenu, $desktopDir)) {
    if (-not [string]::IsNullOrWhiteSpace($lnkDir) -and (Test-Path -LiteralPath $lnkDir)) {
        $sc = $ws.CreateShortcut((Join-Path $lnkDir "TaskGov.lnk"))
        $sc.TargetPath = $SvcPath
        $sc.Arguments = $guiArgs
        $sc.WorkingDirectory = $BinDir
        $sc.IconLocation = "$SvcPath,0"
        $sc.Description = "TaskGov — Deterministic Windows Process Manager & Resource Governor"
        $sc.Save()
    }
}

$uninstKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\TaskGov"
New-Item -Path $uninstKey -Force | Out-Null
Set-ItemProperty -Path $uninstKey -Name "DisplayName" -Value "TaskGov"
Set-ItemProperty -Path $uninstKey -Name "DisplayVersion" -Value "0.3.0"
Set-ItemProperty -Path $uninstKey -Name "Publisher" -Value "TaskGov-RS"
Set-ItemProperty -Path $uninstKey -Name "DisplayIcon" -Value "$SvcPath,0"
Set-ItemProperty -Path $uninstKey -Name "InstallLocation" -Value $InstallDir
Set-ItemProperty -Path $uninstKey -Name "UninstallString" -Value $uninstCmd
Set-ItemProperty -Path $uninstKey -Name "NoModify" -Type DWord -Value 1
Set-ItemProperty -Path $uninstKey -Name "NoRepair" -Type DWord -Value 1

# 4. Verify Named Pipe service readiness
Write-Host "[3/4] Waiting for TaskGov background service..." -ForegroundColor Yellow
$ready = $false
for ($i = 0; $i -lt 30; $i++) {
    Start-Sleep -Milliseconds 300
    $prevPref = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    & $WtmPath service query --cmd ping --pipe $Pipe 2>$null | Out-Null
    $rc = $LASTEXITCODE
    $ErrorActionPreference = $prevPref
    if ($rc -eq 0) { $ready = $true; break }
}
if (-not $ready) {
    throw "TaskGov background service did not answer on $Pipe — check $LogDir\setup.log"
}

Write-Host "[4/4] TaskGov is ready." -ForegroundColor Green
Write-Host "  Desktop app : wtm gui"
Write-Host "  Web console : wtm web"
Write-Host "  Uninstall   : wtm uninstall"
Write-Host ""

if (-not $NoLaunch) {
    Start-Process -FilePath $SvcPath -ArgumentList "--launch-gui --welcome --install-dir $qInstall --pipe $qPipe"
}

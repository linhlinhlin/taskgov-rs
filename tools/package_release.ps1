<#
.SYNOPSIS
    Builds and stages complete distributable Windows installers & portable binaries for TaskGov-RS.
.DESCRIPTION
    Produces all 3 universal Windows 10/11 x64 distribution formats inside `dist/TaskGov-v<Version>-win64/`:
      1. `TaskGov-Setup-Offline-x64.exe` — Self-contained single-file offline installer (embeds
         XPRESS_HUFF-compressed `wtm.exe` + compile-time SHA-256; verified via `--verify-embedded`).
      2. `TaskGov-v<Version>-x64.msi` — Standard Windows Installer x64 MSI package (embedded LZX:21 CAB,
         verified via `msiexec /a` administrative extraction + bit-exact SHA-256 parity).
      3. `TaskGovSetup.exe` (thin online/bundle installer) + portable `wtm.exe` + `SHA256SUMS.txt`.
#>
param(
    [string]$Toolchain = "+1.97.1-x86_64-pc-windows-msvc",
    [ValidateSet("release", "release-fast")]
    [string]$Profile = "release-fast",
    [string]$Version = "0.9.0"
)

$ErrorActionPreference = "Stop"
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

# 1. Build portable `wtm.exe` and thin `TaskGovSetup.exe` (explicitly without embedded payload)
Write-Host "[1/5] Building wtm.exe & thin TaskGovSetup.exe (--profile $Profile)..." -ForegroundColor Cyan
Remove-Item Env:TASKGOV_EMBED_WTM_PATH -ErrorAction SilentlyContinue
cargo $Toolchain build --profile $Profile --bin wtm --bin TaskGovSetup
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$targetDir = Join-Path $root "target\$Profile"
$wtmBin = Join-Path $targetDir "wtm.exe"
$setupBin = Join-Path $targetDir "TaskGovSetup.exe"
if (-not (Test-Path $wtmBin)) { throw "Missing built wtm.exe at $wtmBin" }
if (-not (Test-Path $setupBin)) { throw "Missing built TaskGovSetup.exe at $setupBin" }

Write-Host "[2/5] Staging dist/TaskGov-v$Version-win64..." -ForegroundColor Cyan
$stage = Join-Path $root "dist\TaskGov-v$Version-win64"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force -Path $stage | Out-Null

$stagedThinSetup = Join-Path $stage "TaskGovSetup.exe"
Copy-Item $setupBin $stagedThinSetup
Copy-Item $wtmBin (Join-Path $stage "wtm.exe")
Copy-Item $wtmBin (Join-Path $stage "wtm-windows-x86_64.exe")
Copy-Item (Join-Path $root "taskgov.toml") (Join-Path $stage "taskgov.toml")
Copy-Item (Join-Path $root "tools\install.ps1") (Join-Path $stage "install.ps1")
Copy-Item (Join-Path $root "README.md") (Join-Path $stage "README.md")

# 2. Build self-contained offline single-file EXE installer (`TaskGov-Setup-Offline-x64.exe`)
Write-Host "[3/5] Building self-contained offline EXE installer (XPRESS_HUFF + SHA-256)..." -ForegroundColor Cyan
$offlineExe = Join-Path $stage "TaskGov-Setup-Offline-x64.exe"
try {
    $env:TASKGOV_EMBED_WTM_PATH = $wtmBin
    cargo $Toolchain build --profile $Profile --bin TaskGovSetup
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    Copy-Item $setupBin $offlineExe
} finally {
    Remove-Item Env:TASKGOV_EMBED_WTM_PATH -ErrorAction SilentlyContinue
}
# Restore thin `TaskGovSetup.exe` in target dir so subsequent local runs remain thin by default
Copy-Item -Force $stagedThinSetup $setupBin

# Zero-mutation end-to-end verification of the compiled offline installer payload
$verifyProc = Start-Process -FilePath $offlineExe -ArgumentList "--verify-embedded" -Wait -PassThru -NoNewWindow
if ($verifyProc.ExitCode -ne 0) {
    throw "Offline installer self-test (--verify-embedded) failed with exit code $($verifyProc.ExitCode)"
}
Write-Host "  [OK] TaskGov-Setup-Offline-x64.exe --verify-embedded exited 0 (XPRESS_HUFF + SHA-256 + MZ verified)" -ForegroundColor Green

# 3. Build & verify standard Windows Installer x64 MSI (`TaskGov-v<Version>-x64.msi`)
Write-Host "[4/5] Building & verifying Windows Installer MSI (TaskGov-v$Version-x64.msi)..." -ForegroundColor Cyan
$msiPath = Join-Path $stage "TaskGov-v$Version-x64.msi"
& (Join-Path $root "tools\build_msi.ps1") `
    -WtmExe $wtmBin `
    -SetupExe $stagedThinSetup `
    -ConfigPath (Join-Path $root "taskgov.toml") `
    -ReadmePath (Join-Path $root "README.md") `
    -IconPath (Join-Path $root "branding\taskgov.ico") `
    -OutMsi $msiPath `
    -Version $Version
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# 4. Compute deterministic UTF-8 (no BOM) SHA256SUMS.txt covering all staged artifacts
Write-Host "[5/5] Computing SHA256SUMS.txt (UTF-8 without BOM)..." -ForegroundColor Cyan
$sums = Get-ChildItem -File $stage | Sort-Object Name | ForEach-Object {
    $h = (Get-FileHash -Algorithm SHA256 -LiteralPath $_.FullName).Hash.ToLowerInvariant()
    "$h  $($_.Name)"
}
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllLines((Join-Path $stage "SHA256SUMS.txt"), [string[]]$sums, $utf8NoBom)

$setupKb = [math]::Round((Get-Item $stagedThinSetup).Length / 1KB, 1)
$offlineMb = [math]::Round((Get-Item $offlineExe).Length / 1MB, 2)
$msiMb = [math]::Round((Get-Item $msiPath).Length / 1MB, 2)
$wtmMb = [math]::Round((Get-Item (Join-Path $stage "wtm.exe")).Length / 1MB, 2)
Write-Host ""
Write-Host "[PASS] Release bundle staged at $stage" -ForegroundColor Green
Write-Host "  TaskGovSetup.exe              : $setupKb KiB (thin online/bundle installer)"
Write-Host "  TaskGov-Setup-Offline-x64.exe : $offlineMb MiB (self-contained offline single-file EXE)"
Write-Host "  TaskGov-v$Version-x64.msi        : $msiMb MiB (verified Windows Installer MSI)"
Write-Host "  wtm.exe                       : $wtmMb MiB (portable all-in-one engine + GUI + Web)"

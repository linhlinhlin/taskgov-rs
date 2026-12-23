<#
.SYNOPSIS
    Builds and stages a clean distributable Windows release bundle for TaskGov-RS.
.DESCRIPTION
    Compiles `wtm.exe` and `TaskGovSetup.exe` under `--profile release` (or `release-fast`),
    stages them with starter config & docs into `dist/TaskGov-v0.3.0-win64/`, and emits
    deterministic `SHA256SUMS.txt` checksums.
#>
param(
    [string]$Toolchain = "+1.97.1-x86_64-pc-windows-msvc",
    [ValidateSet("release", "release-fast")]
    [string]$Profile = "release-fast",
    [string]$Version = "0.3.0"
)

$ErrorActionPreference = "Stop"
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

Write-Host "[1/3] Building wtm.exe & TaskGovSetup.exe (--profile $Profile)..." -ForegroundColor Cyan
cargo $Toolchain build --profile $Profile --bin wtm --bin TaskGovSetup
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$targetDir = Join-Path $root "target\$Profile"
$wtmBin = Join-Path $targetDir "wtm.exe"
$setupBin = Join-Path $targetDir "TaskGovSetup.exe"
if (-not (Test-Path $wtmBin)) { throw "Missing built wtm.exe at $wtmBin" }
if (-not (Test-Path $setupBin)) { throw "Missing built TaskGovSetup.exe at $setupBin" }

Write-Host "[2/3] Staging dist/TaskGov-v$Version-win64..." -ForegroundColor Cyan
$stage = Join-Path $root "dist\TaskGov-v$Version-win64"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force -Path $stage | Out-Null

Copy-Item $setupBin (Join-Path $stage "TaskGovSetup.exe")
Copy-Item $wtmBin (Join-Path $stage "wtm.exe")
Copy-Item $wtmBin (Join-Path $stage "wtm-windows-x86_64.exe")
Copy-Item (Join-Path $root "taskgov.toml") (Join-Path $stage "taskgov.toml")
Copy-Item (Join-Path $root "tools\install.ps1") (Join-Path $stage "install.ps1")
Copy-Item (Join-Path $root "README.md") (Join-Path $stage "README.md")

Write-Host "[3/3] Computing SHA256SUMS.txt (UTF-8 without BOM)..." -ForegroundColor Cyan
$sums = Get-ChildItem -File $stage | Sort-Object Name | ForEach-Object {
    $h = (Get-FileHash -Algorithm SHA256 -LiteralPath $_.FullName).Hash.ToLowerInvariant()
    "$h  $($_.Name)"
}
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllLines((Join-Path $stage "SHA256SUMS.txt"), [string[]]$sums, $utf8NoBom)

$setupKb = [math]::Round((Get-Item (Join-Path $stage "TaskGovSetup.exe")).Length / 1KB, 1)
$wtmMb = [math]::Round((Get-Item (Join-Path $stage "wtm.exe")).Length / 1MB, 2)
Write-Host ""
Write-Host "[PASS] Release bundle staged at $stage" -ForegroundColor Green
Write-Host "  TaskGovSetup.exe : $setupKb KiB"
Write-Host "  wtm.exe          : $wtmMb MiB"

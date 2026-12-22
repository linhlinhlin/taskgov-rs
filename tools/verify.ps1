# Single-command deterministic verification gate for TaskGov-RS (Layer 1-5).
# Mirrors .github/workflows/ci.yml cleanly on Windows PowerShell 5.1+.
param(
    [string]$Toolchain = "+1.97.1-x86_64-pc-windows-msvc",
    [switch]$SkipReleaseBuild
)

$ErrorActionPreference = "Stop"
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

Write-Host "[1/4] Checking Rust toolchain ($Toolchain)..." -ForegroundColor Cyan
cargo $Toolchain --version
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "[2/4] Running Clippy (-D warnings, all targets)..." -ForegroundColor Cyan
cargo $Toolchain clippy --workspace --all-targets -- -D warnings
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "[3/4] Running full workspace test suite (Unit + Arch + Formal BFS + 5000-tick DST + Contracts + Live Win32)..." -ForegroundColor Cyan
cargo $Toolchain test --workspace -- --nocapture
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

if (-not $SkipReleaseBuild) {
    Write-Host "[4/4] Building release-fast binary (wtm)..." -ForegroundColor Cyan
    cargo $Toolchain build --profile release-fast --bin wtm
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

Write-Host "`n[PASS] All TaskGov-RS deterministic verification gates succeeded." -ForegroundColor Green

# Single-command local deterministic verification gate for TaskGov-RS (Layers 1-5):
# toolchain check, rustfmt --check, Clippy -D warnings, JS syntax + unit tests,
# full workspace test suite, and optional release-fast binary build.
param(
    [string]$Toolchain = "+1.97.1-x86_64-pc-windows-msvc",
    [switch]$SkipReleaseBuild
)

$ErrorActionPreference = "Stop"
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

Write-Host "[1/6] Checking Rust toolchain ($Toolchain)..." -ForegroundColor Cyan
cargo $Toolchain --version
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "[2/6] Checking formatting (rustfmt --check)..." -ForegroundColor Cyan
cargo $Toolchain fmt --all -- --check
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "[3/6] Running Clippy (-D warnings, all targets, TigerStyle lints)..." -ForegroundColor Cyan
cargo $Toolchain clippy --workspace --all-targets -- -D warnings
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "[4/6] Checking modular Web Console JS syntax and pure domain unit tests..." -ForegroundColor Cyan
Get-ChildItem crates/taskgov-cli/src/web/assets -Include *.js,*.mjs -Recurse | ForEach-Object {
    node --check $_.FullName
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}
node --test crates/taskgov-cli/src/web/assets/domain.test.mjs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "[5/6] Running full workspace test suite (Unit + Arch DAG/750-LOC/Wire + Formal BFS + 5000-tick DST + Contracts + Live Win32)..." -ForegroundColor Cyan
cargo $Toolchain test --workspace -- --nocapture
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

if (-not $SkipReleaseBuild) {
    Write-Host "[6/6] Building release-fast binaries (wtm + TaskGovSetup)..." -ForegroundColor Cyan
    cargo $Toolchain build --profile release-fast --bin wtm --bin TaskGovSetup
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

Write-Host "`n[PASS] All TaskGov-RS deterministic verification gates succeeded." -ForegroundColor Green

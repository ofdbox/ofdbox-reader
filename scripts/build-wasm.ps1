# Builds the browser engine port and generates its JS glue.
#
#   scripts/build-wasm.ps1 [-Dev]
#
# Output: ui/src/engine/pkg/ (gitignored). The UI imports it through
# ui/src/engine/wasm-port.ts; nothing else in the tree depends on the artifact.
#
# Requirements: the wasm32-unknown-unknown target, `wasm-bindgen` (same version as the
# wasm-bindgen crate in Cargo.lock) and optionally `wasm-opt` from binaryen.

[CmdletBinding()]
param(
    [switch]$Dev,
    # Extra cargo features, e.g. -Features hayro-syntax to ship the hayro PDF backend.
    [string[]]$Features = @()
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$crate = Join-Path $root 'crates/ofdbox-reader-wasm'
$out = Join-Path $root 'ui/src/engine/pkg'
$profile = if ($Dev) { 'dev' } else { 'release' }
$targetDir = Join-Path $root "target/wasm32-unknown-unknown/$profile"
$wasm = Join-Path $targetDir 'ofdbox_reader_wasm.wasm'

# Native tools write warnings to stderr; without this helper PowerShell 5.1 turns them into
# terminating errors before $LASTEXITCODE can be checked.
function Invoke-Native {
    param([string]$Label, [scriptblock]$Command)
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & $Command 2>&1 | ForEach-Object { "$_" }
    } finally {
        $ErrorActionPreference = $previous
    }
    if ($LASTEXITCODE -ne 0) { throw "$Label failed (exit $LASTEXITCODE)" }
}

# The release profile uses fat LTO + one codegen unit, which is impractical for iteration.
if (-not $Dev) {
    if (-not $env:CARGO_PROFILE_RELEASE_LTO) { $env:CARGO_PROFILE_RELEASE_LTO = 'thin' }
    if (-not $env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS) { $env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '16' }
}

Push-Location $root
try {
    Write-Host "building $crate ($profile) for wasm32-unknown-unknown"
    $featureArgs = if ($Features.Count -gt 0) { @('--features', ($Features -join ',')) } else { @() }
    if ($Dev) {
        Invoke-Native 'cargo build' { cargo build -p ofdbox-reader-wasm --target wasm32-unknown-unknown @featureArgs }
    } else {
        Invoke-Native 'cargo build' { cargo build -p ofdbox-reader-wasm --release --target wasm32-unknown-unknown @featureArgs }
    }
    if (-not (Test-Path $wasm)) { throw "wasm artifact not found: $wasm" }

    New-Item -ItemType Directory -Force -Path $out | Out-Null
    Write-Host "generating glue into $out"
    Invoke-Native 'wasm-bindgen' { wasm-bindgen --target web --out-dir $out --out-name ofdbox_reader_wasm $wasm }

    $bg = Join-Path $out 'ofdbox_reader_wasm_bg.wasm'
    if (Get-Command wasm-opt -ErrorAction SilentlyContinue) {
        Write-Host 'optimizing with wasm-opt -Oz'
        Invoke-Native 'wasm-opt' { wasm-opt -Oz --enable-simd $bg -o $bg }
    } else {
        Write-Warning 'wasm-opt not found; install binaryen for a smaller bundle'
    }

    $size = (Get-Item $bg).Length
    Write-Host ("wasm bundle: {0:N2} MB ({1} bytes)" -f ($size / 1MB), $size)
} finally {
    Pop-Location
}

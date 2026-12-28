#Requires -Version 7.0
<#
.SYNOPSIS
Runs Harbor's standalone local overlay-only Liquid Glass vs opaque benchmark (ADR 0147).
.DESCRIPTION
Builds `harbor-widget --example glass_chrome_bench` in release mode and executes it on
DX12 hardware GPU (and optionally WARP fallback) to measure concurrent floating overlays
against ADR 0147's soft target budgets (`<= 2.5 ms` p95 added GPU frame time and
`<= 64 MiB` total offscreen backdrop VRAM at `2560x1440@2.0x` live) and verify `0`
offscreen VRAM on flat docked chrome / opaque fallback.
#>
[CmdletBinding()]
param(
    [ValidateSet('hardware', 'warp', 'both')]
    [string]$Adapter = 'both',
    [string]$OutputPath = ''
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

Write-Host "Building glass_chrome_bench (release)..."
cargo build --locked --release -p harbor-widget --example glass_chrome_bench
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$exe = Join-Path (Join-Path (Join-Path 'target' 'release') 'examples') 'glass_chrome_bench.exe'
$modes = if ($Adapter -eq 'both') { @('hardware', 'warp') } else { @($Adapter) }
$lines = New-Object System.Collections.Generic.List[string]
$lines.Add("# Liquid-Glass Overlay Benchmark Snapshot (ADR 0147)")
$lines.Add("Soft Targets at 2560x1440@2.0x live: <= 2.5 ms p95 added GPU frame time, <= 64 MiB offscreen VRAM")
$lines.Add("Timestamp UTC: $((Get-Date).ToUniversalTime().ToString('o'))")
$lines.Add("Commit: $(git rev-parse HEAD)")
$lines.Add("")

foreach ($mode in $modes) {
    $lines.Add("## Adapter: $mode")
    $benchArgs = @('--adapter', $mode)
    if ($mode -eq 'warp') {
        $benchArgs += @('--warmup', '2', '--frames', '5', '--viewport', '1280x800@1.0x')
        $lines.Add("Note: WARP software rasterizer capped to 2 warmup + 5 timed frames at 1280x800@1.0x to avoid multi-minute CPU stalls.")
    }
    Write-Host "Running $mode ($($benchArgs -join ' '))..."
    $out = @(& $exe @benchArgs | ForEach-Object {
        Write-Host $_
        $_
    })
    if ($LASTEXITCODE -ne 0) {
        $lines.Add("FAILED (exit $LASTEXITCODE)")
        if ($mode -eq 'hardware') {
            Write-Warning "Hardware adapter benchmark failed with exit $LASTEXITCODE."
            continue
        }
        exit $LASTEXITCODE
    }
    foreach ($line in $out) {
        $lines.Add($line)
    }
    $lines.Add("")
}

$text = ($lines -join [Environment]::NewLine) + [Environment]::NewLine
if ($OutputPath) {
    $parent = Split-Path -Parent $OutputPath
    if ($parent) { [void](New-Item -ItemType Directory -Force -Path $parent) }
    Set-Content -LiteralPath $OutputPath -Value $text -Encoding utf8
    Write-Host "Saved benchmark output to $OutputPath"
}
Write-Output $text

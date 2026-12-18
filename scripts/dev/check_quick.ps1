#Requires -Version 5.1
# Run fast local CI-aligned checks (formatting, docs, layout, and version/fixture lockfile sync).
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$repoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)

function Invoke-QuickCheck([string]$Label, [scriptblock]$Action) {
    Write-Output "==> $Label"
    & $Action
    if ($LASTEXITCODE -ne 0) {
        throw "Quick check failed: $Label (exit code $LASTEXITCODE)"
    }
}

Push-Location $repoRoot
try {
    Invoke-QuickCheck 'cargo fmt --all -- --check' { cargo fmt --all -- --check }
    Invoke-QuickCheck 'python scripts/docs/check_docs.py' { python scripts/docs/check_docs.py }
    Invoke-QuickCheck 'python scripts/ci/check_layout.py' { python scripts/ci/check_layout.py }
    Invoke-QuickCheck 'package_windows.ps1 -ValidateVersionOnly' {
        & (Join-Path $repoRoot 'scripts/packaging/package_windows.ps1') -ValidateVersionOnly
    }
    Write-Output 'PASS: all fast local checks succeeded.'
} finally {
    Pop-Location
}

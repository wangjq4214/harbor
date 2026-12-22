#Requires -Version 7.0
<#
.SYNOPSIS
Build and run Harbor with either upstream Cargo or huacnlee/cargo.
.DESCRIPTION
Stage the complete pinned ConPTY runtime beside Cargo's reported executable on
every invocation, including fresh/cache-hit builds. No shared-cache layout is
assumed. CI can continue using upstream Cargo directly.
.PARAMETER BuildOnly
Stage the runtime and return the executable path without starting Harbor.
.PARAMETER CargoPath
Cargo command or executable path. Defaults to the Cargo already on PATH.
.PARAMETER KeepServer
Keep any running dev harbor-server for this repository/profile instead of stopping it before rebuilding.
#>
[CmdletBinding()]
param(
    [switch]$Release,
    [switch]$BuildOnly,
    [switch]$KeepServer,
    [string]$CargoPath = 'cargo',
    [string[]]$AppArgs = @()
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (-not $IsWindows) { throw 'Harbor development launch requires Windows.' }
$repoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)

. (Join-Path $PSScriptRoot 'conpty_staging.ps1')

function Get-HarborDevInstance([string]$Root, [bool]$IsRelease) {
    $canonical = [IO.Path]::GetFullPath($Root).TrimEnd('\', '/').ToLowerInvariant()
    $bytes = [Text.Encoding]::UTF8.GetBytes($canonical)
    $hashBytes = [Security.Cryptography.SHA256]::HashData($bytes)
    $hash = [Convert]::ToHexString($hashBytes).Substring(0, 12).ToLowerInvariant()
    $profile = if ($IsRelease) { 'release' } else { 'debug' }
    return "dev-$profile-$hash"
}

function Stop-MatchingDevServer([string]$InstanceId) {
    $escaped = [regex]::Escape($InstanceId)
    $pattern = "(?:^|\s)--instance(?:=|\s+)(?:`"|')?$escaped(?:`"|')?(?:\s|$)"
    $procs = @(Get-CimInstance -ClassName Win32_Process -Filter "Name = 'harbor-server.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.CommandLine -and ($_.CommandLine -match $pattern) -and $_.ExecutablePath })
    foreach ($proc in $procs) {
        $siblingHarbor = Join-Path (Split-Path -Parent $proc.ExecutablePath) 'harbor.exe'
        if (Test-Path -LiteralPath $siblingHarbor -PathType Leaf) {
            Write-Host "Stopping stale dev server for instance '$InstanceId' (PID $($proc.ProcessId))..."
            & $siblingHarbor --quit-server --instance $InstanceId | Out-Null
        }
    }
}

$devInstance = Get-HarborDevInstance $repoRoot ([bool]$Release)

Push-Location $repoRoot
try {
    $version = & $CargoPath --version
    if ($LASTEXITCODE -ne 0) { throw 'Could not identify Cargo.' }
    $flavor = if ("$version" -match 'huacnlee/cargo') { 'huacnlee/cargo (shared build cache)' } else { 'standard/other Cargo' }
    Write-Host "Using $flavor`: $version"
    Write-Host "Using dev instance: $devInstance"
    if (-not $BuildOnly -and -not $KeepServer) {
        Stop-MatchingDevServer $devInstance
    }
    $buildArgs = @('build', '--locked', '--package', 'harbor', '--bin', 'harbor', '--package', 'harbor-server', '--bin', 'harbor-server', '--message-format=json-render-diagnostics')
    if ($Release) { $buildArgs += '--release' }
    $executables = [Collections.Generic.HashSet[string]]::new()
    & $CargoPath @buildArgs | ForEach-Object {
        $record = ConvertFrom-Json -InputObject $_
        if ($record.reason -eq 'compiler-message' -and $record.message.rendered) {
            Write-Host $record.message.rendered -NoNewline
        }
        if ($record.reason -eq 'compiler-artifact' -and
            $record.target.name -eq 'harbor' -and 'bin' -in $record.target.kind -and
            $record.manifest_path -eq (Join-Path $repoRoot 'Cargo.toml') -and
            $record.executable) {
            [void]$executables.Add($record.executable)
        }
    }
    if ($LASTEXITCODE -ne 0) { throw 'Harbor build failed; nothing was staged or launched.' }
    if ($executables.Count -ne 1) { throw 'Cargo did not report exactly one Harbor executable.' }
    $executable = @($executables)[0]
    if (-not (Test-Path -LiteralPath $executable -PathType Leaf)) { throw "Missing executable: $executable" }
    Stage-Conpty $executable $repoRoot
    if ($BuildOnly) {
        Write-Output $executable
    } else {
        & $executable --instance $devInstance @AppArgs
        exit $LASTEXITCODE
    }
} finally {
    Pop-Location
}

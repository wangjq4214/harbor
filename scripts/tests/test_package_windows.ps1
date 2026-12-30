#Requires -Version 5.1
# Consumer-visible rejection checks; runtime checks use a real built release.
[CmdletBinding()]
param([string]$ReleaseDirectory, [string]$MsiPath)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$repoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$packager = Join-Path $repoRoot 'scripts/packaging/package_windows.ps1'
$temporary = Join-Path ([IO.Path]::GetTempPath()) ('harbor-package-tests-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $temporary | Out-Null

function Assert-Rejected([scriptblock]$Action, [string]$Message) {
    $rejected = $false
    try { & $Action | Out-Null } catch {
        if ($_.Exception.Message -notmatch $Message) { throw }
        $rejected = $true
    }
    if (-not $rejected) { throw "Expected rejection matching: $Message" }
}

try {
    . (Join-Path $repoRoot 'scripts/packaging/windows_package_version.ps1')
    foreach ($version in @('0.0.0', '255.255.65535')) { Assert-WindowsPackageVersion $version }
    $msiBuilder = Join-Path $repoRoot 'scripts/packaging/build_windows_msi.ps1'
    foreach ($version in @('256.0.0', '0.256.0', '0.0.65536', '18446744073709551616.0.0', '0.1.0-rc.1')) {
        $message = if ($version.Contains('-')) { 'Only stable' } else { 'cannot be represented' }
        Assert-Rejected {
            & $msiBuilder -PayloadDirectory $temporary -Version $version -OutputPath (Join-Path $temporary 'invalid.msi')
        } $message
    }
    Assert-Rejected { Assert-WindowsPackageVersion '01.0.0' } 'Only stable'
    if (Test-Path -LiteralPath (Join-Path $temporary 'invalid.msi')) { throw 'Invalid MSI version produced an artifact.' }
    Assert-Rejected { & $packager -ValidateVersionOnly -ReleaseTag 'v999.999.999' } 'must exactly match'
    Assert-Rejected { & $packager -ValidateVersionOnly -ReleaseTag 'v0.1.0-rc.1' } 'must exactly match'

    # Exercise the real entry point against minimal valid Cargo packages, not a mocked parser.
    $fixture = Join-Path $temporary 'version-fixture'
    New-Item -ItemType Directory -Path (Join-Path $fixture 'scripts/packaging') -Force | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $fixture 'src') | Out-Null
    Copy-Item -LiteralPath $packager -Destination (Join-Path $fixture 'scripts/packaging/package_windows.ps1')
    Copy-Item -LiteralPath (Join-Path $repoRoot 'scripts/packaging/windows_package_version.ps1') -Destination (Join-Path $fixture 'scripts/packaging/windows_package_version.ps1')
    [IO.File]::WriteAllText((Join-Path $fixture 'src/main.rs'), 'fn main() {}')
    foreach ($version in @('256.0.0', '0.256.0', '0.0.65536', '0.1.0-rc.1')) {
        [IO.File]::WriteAllText((Join-Path $fixture 'Cargo.toml'), "[package]`nname = 'harbor'`nversion = '$version'`nedition = '2024'`n")
        Push-Location $fixture
        try {
            & cargo generate-lockfile
            if ($LASTEXITCODE -ne 0) { throw 'Could not prepare version fixture.' }
        } finally { Pop-Location }
        if ($version.Contains('-')) {
            Assert-Rejected { & (Join-Path $fixture 'scripts/packaging/package_windows.ps1') -ValidateVersionOnly } 'Only stable'
        } else {
            Assert-Rejected { & (Join-Path $fixture 'scripts/packaging/package_windows.ps1') -ValidateVersionOnly } 'cannot be represented'
        }
    }

    # Ensure -ValidateVersionOnly also detects an out-of-sync view-macro-renamed fixture Cargo.lock.
    & $packager -ValidateVersionOnly | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Repository -ValidateVersionOnly check failed.' }
    $lockFixture = Join-Path $temporary 'lock-fixture'
    foreach ($dir in @('scripts/packaging', 'src', 'crates/harbor-widget/src', 'crates/harbor-widget-macros/tests/fixtures/view-macro-renamed/src')) {
        New-Item -ItemType Directory -Path (Join-Path $lockFixture $dir) -Force | Out-Null
    }
    Copy-Item -LiteralPath $packager -Destination (Join-Path $lockFixture 'scripts/packaging/package_windows.ps1')
    Copy-Item -LiteralPath (Join-Path $repoRoot 'scripts/packaging/windows_package_version.ps1') -Destination (Join-Path $lockFixture 'scripts/packaging/windows_package_version.ps1')
    [IO.File]::WriteAllText((Join-Path $lockFixture 'Cargo.toml'), "[package]`nname = 'harbor'`nversion = '0.1.0'`nedition = '2024'`n[workspace]`nmembers = ['.', 'crates/harbor-widget']`n")
    [IO.File]::WriteAllText((Join-Path $lockFixture 'src/main.rs'), 'fn main() {}')
    [IO.File]::WriteAllText((Join-Path $lockFixture 'crates/harbor-widget/Cargo.toml'), "[package]`nname = 'harbor-widget'`nversion = '0.1.0'`nedition = '2024'`n")
    [IO.File]::WriteAllText((Join-Path $lockFixture 'crates/harbor-widget/src/lib.rs'), '')
    Push-Location $lockFixture
    try {
        & cargo generate-lockfile
        if ($LASTEXITCODE -ne 0) { throw 'Could not prepare root lockfile for lock-fixture.' }
    } finally { Pop-Location }
    $renamedDir = Join-Path $lockFixture 'crates/harbor-widget-macros/tests/fixtures/view-macro-renamed'
    [IO.File]::WriteAllText((Join-Path $renamedDir 'Cargo.toml'), "[package]`nname = 'view-macro-renamed-fixture'`nversion = '0.0.0'`nedition = '2024'`n[workspace]`n[dependencies]`nwidget_alias = { package = 'harbor-widget', path = '../../../../harbor-widget' }`n")
    [IO.File]::WriteAllText((Join-Path $renamedDir 'src/lib.rs'), '')
    Push-Location $renamedDir
    try {
        & cargo generate-lockfile
        if ($LASTEXITCODE -ne 0) { throw 'Could not prepare renamed fixture lockfile.' }
    } finally { Pop-Location }
    [IO.File]::WriteAllText((Join-Path $lockFixture 'crates/harbor-widget/Cargo.toml'), "[package]`nname = 'harbor-widget'`nversion = '0.1.1'`nedition = '2024'`n")
    Push-Location $lockFixture
    try {
        & cargo generate-lockfile
        if ($LASTEXITCODE -ne 0) { throw 'Could not refresh root lockfile for lock-fixture.' }
    } finally { Pop-Location }
    Assert-Rejected { & (Join-Path $lockFixture 'scripts/packaging/package_windows.ps1') -ValidateVersionOnly } 'out of sync'
    Write-Output 'PASS: mismatched/prerelease tags, MSI numeric bounds, and stale fixture Cargo.lock are rejected.'

    # Offline build-path regression: Cargo supplies only the executable, never
    # staging ConPTY as a build-script side effect (also models a cache hit).
    $stagingFixture = Join-Path $temporary 'staging fixture'
    foreach ($directory in @('scripts/packaging', 'scripts/dev', 'scripts/setup', 'third_party/conpty/x64',
        'third_party/conpty/arm64', 'third_party/conpty/x86')) {
        New-Item -ItemType Directory -Force -Path (Join-Path $stagingFixture $directory) | Out-Null
    }
    foreach ($name in @('package_windows.ps1', 'windows_package_version.ps1')) {
        Copy-Item -LiteralPath (Join-Path $repoRoot "scripts/packaging/$name") -Destination (Join-Path $stagingFixture "scripts/packaging/$name")
    }
    Copy-Item -LiteralPath (Join-Path $repoRoot 'scripts/dev/conpty_staging.ps1') -Destination (Join-Path $stagingFixture 'scripts/dev/conpty_staging.ps1')
    [IO.File]::WriteAllText((Join-Path $stagingFixture 'scripts/setup/fetch_conpty.ps1'), '# Offline pinned-runtime fixture; never download.')
    foreach ($relative in @('LICENSE', 'config.example.toml', 'third_party/conpty/LICENSE', 'third_party/conpty/VERSION')) {
        [IO.File]::WriteAllText((Join-Path $stagingFixture $relative), $relative)
    }
    # Compile a versioned x64 PE fixture, but never execute it. It imports no VC CRT.
    $stagingBinary = Join-Path $temporary 'fixture.exe'
    $stagingSource = Join-Path $temporary 'fixture.cs'
    [IO.File]::WriteAllText($stagingSource, '[assembly: System.Reflection.AssemblyInformationalVersion("0.1.0")] class Fixture { static void Main() {} }')
    $csc = Join-Path ([Environment]::GetFolderPath('Windows')) 'Microsoft.NET/Framework64/v4.0.30319/csc.exe'
    & $csc /nologo /target:exe /platform:x64 "/out:$stagingBinary" $stagingSource
    if ($LASTEXITCODE -ne 0) { throw 'Could not compile packaging PE fixture.' }
    $stagingRuntime = Join-Path $stagingFixture 'third_party/conpty'
    $stagingHashes = foreach ($arch in @('x64', 'arm64', 'x86')) {
        foreach ($name in @('conpty.dll', 'OpenConsole.exe')) {
            $file = Join-Path $stagingRuntime "$arch/$name"
            Copy-Item -LiteralPath $stagingBinary -Destination $file
            "$( (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash )  $arch/$name"
        }
    }
    [IO.File]::WriteAllLines((Join-Path $stagingRuntime 'SHA256SUMS'), [string[]]$stagingHashes)
    $stagingTarget = Join-Path $temporary 'separate target directory'
    $stagingRelease = Join-Path $stagingTarget 'x86_64-pc-windows-msvc/release'
    $stagingPackager = Join-Path $stagingFixture 'scripts/packaging/package_windows.ps1'
    $stagingBuildExit = 0
    & {
        # Function scope is isolated: subsequent real Cargo checks are unaffected.
        function cargo {
            if ($args[0] -eq 'metadata') {
                @{ packages = @(@{ name = 'harbor'; version = '0.1.0'; manifest_path = (Join-Path $stagingFixture 'Cargo.toml') }); target_directory = $stagingTarget } | ConvertTo-Json -Depth 5
            } elseif ($args[0] -eq 'build') {
                if ($stagingBuildExit -ne 0) { $global:LASTEXITCODE = $stagingBuildExit; return }
                New-Item -ItemType Directory -Force -Path $stagingRelease | Out-Null
                Copy-Item -LiteralPath $stagingBinary -Destination (Join-Path $stagingRelease 'harbor.exe') -Force
                Copy-Item -LiteralPath $stagingBinary -Destination (Join-Path $stagingRelease 'harbor-server.exe') -Force
            } else { throw "Unexpected Cargo command: $args" }
            $global:LASTEXITCODE = 0
        }
        foreach ($attempt in 1..2) {
            $stagingOutput = Join-Path $temporary "staging-output-$attempt"
            $zip = & $stagingPackager -Format Zip -OutputDirectory $stagingOutput
            $archive = [IO.Compression.ZipFile]::OpenRead($zip)
            try {
                foreach ($relative in @('conpty.dll', 'x64/OpenConsole.exe', 'arm64/OpenConsole.exe', 'x86/OpenConsole.exe', 'LICENSE', 'VERSION')) {
                    $entry = $archive.GetEntry("conpty/$relative")
                    if (-not $entry) { throw "Build without runtime side effects omitted conpty/$relative" }
                    $pinned = if ($relative -eq 'conpty.dll') { 'x64/conpty.dll' } else { $relative }
                    $stream = $entry.Open()
                    $sha = [Security.Cryptography.SHA256]::Create()
                    try { $actual = [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-', '') }
                    finally { $sha.Dispose(); $stream.Dispose() }
                    if ($actual -ne (Get-FileHash -LiteralPath (Join-Path $stagingRuntime $pinned) -Algorithm SHA256).Hash) {
                        throw "Staged ZIP content differs from pinned source: $relative"
                    }
                }
            } finally { $archive.Dispose() }
            Remove-Item -LiteralPath (Join-Path $stagingRelease 'conpty') -Recurse -Force
        }
        # -SkipBuild remains validation-only: missing payloads must not be repaired.
        $stagingRejectedOutput = Join-Path $temporary 'staging-rejected-output'
        Assert-Rejected { & $stagingPackager -Format Zip -SkipBuild -ReleaseDirectory $stagingRelease -OutputDirectory $stagingRejectedOutput } 'Missing required release payload'
        if ((Test-Path -LiteralPath $stagingRejectedOutput) -or (Test-Path -LiteralPath (Join-Path $stagingRelease 'conpty'))) {
            throw '-SkipBuild unexpectedly staged runtime files or created outputs.'
        }
        $stagingBuildExit = 17
        Assert-Rejected { & $stagingPackager -Format Zip -OutputDirectory $stagingRejectedOutput } 'release build failed'
        if ((Test-Path -LiteralPath $stagingRejectedOutput) -or (Test-Path -LiteralPath (Join-Path $stagingRelease 'conpty'))) {
            throw 'Failed build unexpectedly staged runtime files or created outputs.'
        }
    }
    Write-Output 'PASS: packaging stages the complete pinned runtime after builds/cache hits; -SkipBuild still rejects missing payloads.'
    if ($ReleaseDirectory) {
        $release = (Resolve-Path -LiteralPath $ReleaseDirectory).Path
        $payload = Join-Path $temporary 'release'
        New-Item -ItemType Directory -Path $payload | Out-Null
        Copy-Item -LiteralPath (Join-Path $release 'harbor.exe') -Destination $payload
        Copy-Item -LiteralPath (Join-Path $release 'harbor-server.exe') -Destination $payload
        Copy-Item -LiteralPath (Join-Path $release 'conpty') -Destination $payload -Recurse
        $output = Join-Path $temporary 'artifacts'
        $hostPath = Join-Path $payload 'conpty/x86/OpenConsole.exe'
        Remove-Item -LiteralPath $hostPath
        Assert-Rejected { & $packager -Format Zip -SkipBuild -ReleaseDirectory $payload -OutputDirectory $output } 'Missing required release payload'
        if (Test-Path -LiteralPath $output) { throw 'Missing runtime produced a final artifact directory.' }
        Copy-Item -LiteralPath (Join-Path $release 'conpty/x86/OpenConsole.exe') -Destination $hostPath
        $dll = Join-Path $payload 'conpty/conpty.dll'
        [IO.File]::WriteAllText($dll, 'not the pinned DLL')
        Assert-Rejected { & $packager -Format Zip -SkipBuild -ReleaseDirectory $payload -OutputDirectory $output } 'does not match the pinned'
        if (Test-Path -LiteralPath $output) { throw 'Mismatched runtime produced a final artifact directory.' }
        Write-Output 'PASS: missing and mismatched ConPTY payloads are rejected before artifact creation.'
        # A valid archive must expose normalized nested paths on PowerShell 5.1
        # as well as pwsh; .NET Framework's bulk ZIP creation once broke this.
        $zip = & $packager -Format Zip -SkipBuild -ReleaseDirectory $release -OutputDirectory $output
        Add-Type -AssemblyName @('System.IO.Compression', 'System.IO.Compression.FileSystem')
        $archive = [IO.Compression.ZipFile]::OpenRead($zip)
        try {
            if (@($archive.Entries | Where-Object { $_.FullName.Contains('\') }).Count -ne 0) {
                throw 'ZIP entry names contain Windows path separators.'
            }
            foreach ($relative in @('harbor.exe', 'harbor-server.exe', 'harbor.portable', 'conpty/conpty.dll',
                'conpty/x64/OpenConsole.exe', 'conpty/arm64/OpenConsole.exe',
                'conpty/x86/OpenConsole.exe', 'conpty/LICENSE', 'conpty/VERSION')) {
                if (-not $archive.GetEntry($relative)) { throw "ZIP consumer cannot resolve required path: $relative" }
            }
        } finally { $archive.Dispose() }
        Write-Output 'PASS: real ZIP exposes complete nested runtime paths and portable marker with normalized separators.'
    }
    if ($MsiPath) {
        $installer = New-Object -ComObject WindowsInstaller.Installer
        $database = $installer.OpenDatabase((Resolve-Path -LiteralPath $MsiPath).Path, 0)
        $media = $database.OpenView('SELECT `Cabinet` FROM `Media`')
        $media.Execute() | Out-Null
        $embedded = 0
        try {
            $properties = $database.OpenView('SELECT `Property`, `Value` FROM `Property`')
            $properties.Execute() | Out-Null
            $propertyMap = @{}
            try {
                while ($row = $properties.Fetch()) {
                    $propertyMap[$row.StringData(1)] = $row.StringData(2)
                }
            } finally {
                $properties.Close() | Out-Null
                [Runtime.InteropServices.Marshal]::FinalReleaseComObject($properties) | Out-Null
            }
            if (-not $propertyMap.ContainsKey('SecureCustomProperties')) {
                throw 'MSI Property table is missing SecureCustomProperties.'
            }
            $secureProps = $propertyMap['SecureCustomProperties'].Split(';')
            foreach ($requiredSecure in @('APPLICATIONFOLDER', 'HARBOR_USER_INSTALL_DIR', 'HARBOR_MACHINE_INSTALL_DIR')) {
                if ($requiredSecure -cnotin $secureProps) {
                    throw "SecureCustomProperties is missing $requiredSecure."
                }
            }
            if ($propertyMap['MSIFASTINSTALL'] -cne '7') {
                throw "Expected MSIFASTINSTALL=7, got '$($propertyMap['MSIFASTINSTALL'])'."
            }
            if ($propertyMap['ARPNOMODIFY'] -cne '1') {
                throw "Expected ARPNOMODIFY=1, got '$($propertyMap['ARPNOMODIFY'])'."
            }
            if ($propertyMap['ARPPRODUCTICON'] -cne 'HarborIcon.exe') {
                throw "Expected ARPPRODUCTICON=HarborIcon.exe, got '$($propertyMap['ARPPRODUCTICON'])'."
            }
            foreach ($arpLink in @('ARPHELPLINK', 'ARPURLINFOABOUT')) {
                if ([string]::IsNullOrWhiteSpace($propertyMap[$arpLink])) {
                    throw "MSI Property table is missing non-empty $arpLink."
                }
            }

            $regRows = @{}
            $regView = $database.OpenView('SELECT `Signature_`, `Root`, `Key`, `Name` FROM `RegLocator`')
            $regView.Execute() | Out-Null
            try {
                while ($row = $regView.Fetch()) {
                    $regRows[$row.StringData(1)] = [PSCustomObject]@{
                        Root = [int]$row.IntegerData(2)
                        Key = $row.StringData(3)
                        Name = $row.StringData(4)
                    }
                }
            } finally {
                $regView.Close() | Out-Null
                [Runtime.InteropServices.Marshal]::FinalReleaseComObject($regView) | Out-Null
            }
            foreach ($expectedReg in @(
                @{ Signature = 'HarborUserSearch'; Root = 1; Name = 'Installed' },
                @{ Signature = 'HarborMachineSearch'; Root = 2; Name = 'Installed' },
                @{ Signature = 'HarborUserDirSearch'; Root = 1; Name = 'InstallDir' },
                @{ Signature = 'HarborMachineDirSearch'; Root = 2; Name = 'InstallDir' }
            )) {
                if (-not $regRows.ContainsKey($expectedReg.Signature)) {
                    throw "RegLocator is missing $($expectedReg.Signature)."
                }
                $entry = $regRows[$expectedReg.Signature]
                if ($entry.Root -ne $expectedReg.Root -or $entry.Name -cne $expectedReg.Name -or $entry.Key -cne 'Software\Harbor\Installations') {
                    throw "Unexpected RegLocator entry for $($expectedReg.Signature)."
                }
            }

            $uiSeq = @{}
            $uiView = $database.OpenView('SELECT `Action`, `Sequence` FROM `InstallUISequence`')
            $uiView.Execute() | Out-Null
            try {
                while ($row = $uiView.Fetch()) {
                    $uiSeq[$row.StringData(1)] = [int]$row.IntegerData(2)
                }
            } finally {
                $uiView.Close() | Out-Null
                [Runtime.InteropServices.Marshal]::FinalReleaseComObject($uiView) | Out-Null
            }
            if (-not $uiSeq.ContainsKey('AppSearch') -or -not $uiSeq.ContainsKey('HarborScopeDlg') -or -not $uiSeq.ContainsKey('FindRelatedProducts')) {
                throw 'InstallUISequence is missing AppSearch, HarborScopeDlg, or FindRelatedProducts.'
            }
            if ($uiSeq['AppSearch'] -ge $uiSeq['HarborScopeDlg'] -or $uiSeq['AppSearch'] -ge $uiSeq['FindRelatedProducts']) {
                throw "AppSearch ($($uiSeq['AppSearch'])) must precede HarborScopeDlg ($($uiSeq['HarborScopeDlg'])) and FindRelatedProducts ($($uiSeq['FindRelatedProducts']))."
            }

            $shortcuts = @{}
            $shortcutView = $database.OpenView('SELECT `Name`, `Target`, `Arguments` FROM `Shortcut`')
            $shortcutView.Execute() | Out-Null
            try {
                while ($row = $shortcutView.Fetch()) {
                    $nameParts = $row.StringData(1).Split('|')
                    $displayName = $nameParts[$nameParts.Length - 1]
                    $shortcuts[$displayName] = [PSCustomObject]@{
                        Target = $row.StringData(2)
                        Arguments = $row.StringData(3)
                    }
                }
            } finally {
                $shortcutView.Close() | Out-Null
                [Runtime.InteropServices.Marshal]::FinalReleaseComObject($shortcutView) | Out-Null
            }
            if (-not $shortcuts.ContainsKey('Harbor') -or $shortcuts['Harbor'].Target -cne '[APPLICATIONFOLDER]harbor.exe') {
                throw 'MSI Shortcut table is missing non-advertised Harbor shortcut targeting [APPLICATIONFOLDER]harbor.exe.'
            }
            if (-not $shortcuts.ContainsKey('Uninstall Harbor') -or $shortcuts['Uninstall Harbor'].Target -cne '[System64Folder]msiexec.exe' -or $shortcuts['Uninstall Harbor'].Arguments -cne '/x [ProductCode]') {
                throw 'MSI Shortcut table is missing Uninstall Harbor shortcut invoking [System64Folder]msiexec.exe /x [ProductCode].'
            }
            while ($row = $media.Fetch()) {
                $cabinet = $row.StringData(1)
                if (-not $cabinet -or -not $cabinet.StartsWith('#')) {
                    throw 'MSI requires an external cabinet; a standalone download would fail to install.'
                }
                $name = $cabinet.Substring(1).Replace("'", "''")
                $stream = $database.OpenView("SELECT ``Name`` FROM ``_Streams`` WHERE ``Name``='$name'")
                $stream.Execute() | Out-Null
                try {
                    if ($null -eq $stream.Fetch()) { throw "MSI cabinet stream is missing: $cabinet" }
                } finally {
                    $stream.Close() | Out-Null
                    [Runtime.InteropServices.Marshal]::FinalReleaseComObject($stream) | Out-Null
                }
                $embedded++
            }
            if ($embedded -eq 0) { throw 'MSI has no embedded application payload cabinet.' }

            # Verify MajorUpgrade enables same-version upgrades while keeping strict downgrades blocked.
            $upgradeRows = @{}
            $upgradeView = $database.OpenView('SELECT `VersionMin`, `VersionMax`, `Attributes`, `ActionProperty` FROM `Upgrade`')
            $upgradeView.Execute() | Out-Null
            try {
                while ($row = $upgradeView.Fetch()) {
                    $actionProperty = $row.StringData(4)
                    $upgradeRows[$actionProperty] = [PSCustomObject]@{
                        VersionMin = $row.StringData(1)
                        VersionMax = $row.StringData(2)
                        Attributes = [int]$row.IntegerData(3)
                    }
                }
            } finally {
                $upgradeView.Close() | Out-Null
                [Runtime.InteropServices.Marshal]::FinalReleaseComObject($upgradeView) | Out-Null
            }
            if (-not $upgradeRows.ContainsKey('WIX_UPGRADE_DETECTED')) {
                throw 'MSI Upgrade table is missing WIX_UPGRADE_DETECTED.'
            }
            if (($upgradeRows['WIX_UPGRADE_DETECTED'].Attributes -band 512) -eq 0) {
                throw "MSI Upgrade table does not allow same-version upgrades (WIX_UPGRADE_DETECTED Attributes=$($upgradeRows['WIX_UPGRADE_DETECTED'].Attributes))."
            }
            if (-not $upgradeRows.ContainsKey('WIX_DOWNGRADE_DETECTED')) {
                throw 'MSI Upgrade table is missing WIX_DOWNGRADE_DETECTED.'
            }
            $downgradeAttrs = $upgradeRows['WIX_DOWNGRADE_DETECTED'].Attributes
            if (($downgradeAttrs -band 2) -eq 0 -or ($downgradeAttrs -band 256) -ne 0) {
                throw "MSI Upgrade table does not strictly detect downgrades (WIX_DOWNGRADE_DETECTED Attributes=$downgradeAttrs)."
            }
        } finally {
            $media.Close() | Out-Null
            foreach ($item in @($media, $database, $installer)) {
                [Runtime.InteropServices.Marshal]::FinalReleaseComObject($item) | Out-Null
            }
        }
        Write-Output 'PASS: MSI payload cabinets are embedded and present; no sibling cabinet download is needed.'
        Write-Output 'PASS: MSI Upgrade table allows same-version upgrades and keeps strict downgrades blocked.'

        # Reproduce an interactive switch after MSI cached per-user standard
        # folders. Costing only: no InstallInitialize/InstallFiles actions run.
        if (-not ('HarborPackagingMsiUi' -as [type])) {
            Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class HarborPackagingMsiUi {
    [DllImport("msi.dll")]
    public static extern uint MsiSetInternalUI(uint level, IntPtr owner);
}
'@
        }
        $previousUi = [HarborPackagingMsiUi]::MsiSetInternalUI(2, [IntPtr]::Zero)
        $costInstaller = $null
        $session = $null
        try {
            $costInstaller = New-Object -ComObject WindowsInstaller.Installer
            $session = $costInstaller.OpenPackage((Resolve-Path -LiteralPath $MsiPath).Path, 0)
            $session.GetType().InvokeMember('Property', [Reflection.BindingFlags]::SetProperty,
                $null, $session, @('ALLUSERS', '1')) | Out-Null
            $session.GetType().InvokeMember('Property', [Reflection.BindingFlags]::SetProperty,
                $null, $session, @('MSIINSTALLPERUSER', '')) | Out-Null
            foreach ($action in @('AppSearch', 'CostInitialize', 'FileCost', 'HarborMachineDirectory', 'CostFinalize')) {
                if ($session.DoAction($action) -ne 1) { throw "MSI costing action failed: $action" }
            }
            $expected = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'Harbor'
            $actual = $session.TargetPath('APPLICATIONFOLDER').TrimEnd('\')
            if ($actual -ine $expected) {
                throw "Late machine-scope choice retained a redirected directory: $actual; expected $expected"
            }
        } finally {
            foreach ($item in @($session, $costInstaller)) {
                if ($null -ne $item) { [Runtime.InteropServices.Marshal]::FinalReleaseComObject($item) | Out-Null }
            }
            [HarborPackagingMsiUi]::MsiSetInternalUI($previousUi, [IntPtr]::Zero) | Out-Null
        }
        Write-Output 'PASS: late machine-scope selection costs the native Program Files path without installing.'
    }
} finally {
    Remove-Item -LiteralPath $temporary -Recurse -Force
}

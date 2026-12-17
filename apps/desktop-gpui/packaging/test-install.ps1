param([Parameter(Mandatory=$true)][string]$Package, [string]$IdentityProbe)
$ErrorActionPreference = 'Stop'
$Package = (Resolve-Path -LiteralPath $Package).Path
$installer = Join-Path $PSScriptRoot 'install-gpui.ps1'
$temp = Join-Path ([IO.Path]::GetTempPath()) ('pantheon-install-test-' + [Guid]::NewGuid())
New-Item -ItemType Directory -Path $temp | Out-Null
try {
    $root = Join-Path $temp 'Pantheon\gpui'
    $electron = Join-Path $temp 'Hermes-Fork\current'
    New-Item -ItemType Directory -Force $electron | Out-Null
    New-Item -ItemType Directory -Force $root | Out-Null
    $lockPath = Join-Path $root '.update-lock'
    Set-Content -LiteralPath $lockPath 'abandoned legacy marker'
    Set-Content (Join-Path $electron 'sentinel') 'Electron stays unchanged'
    $commit = 'a' * 40
    foreach ($minute in @('1200', '1201')) {
        $build = "20261208.$minute-aaaaaaaaaaaa"
        $fixture = Join-Path $temp $minute
        Copy-Item -LiteralPath $Package $fixture -Recurse
        @{buildId=$build;commit=$commit;builtAt='2026-12-08T12:00:00Z'} | ConvertTo-Json | Set-Content (Join-Path $fixture 'fork-build.json') -Encoding UTF8
        $zip = Join-Path $temp "$minute.zip"
        Compress-Archive -Path "$fixture\*" -DestinationPath $zip
        $manifest = @{buildId=$build;commit=$commit;assets=@{'win32-x64-gpui'=@{
            name="Hermes-gpui-$build-win32-x64.zip";url='https://example.invalid/native.zip';size=(Get-Item $zip).Length;sha256=(Get-FileHash $zip).Hash.ToLowerInvariant()
        }}}
        $json = Join-Path $temp 'latest.json'
        $manifest | ConvertTo-Json -Depth 5 | Set-Content $json
        & $installer -Root $root -ManifestPath $json -ArchivePath $zip -NoLaunch -NoShortcut
        if ((Get-Item (Join-Path $root 'current')).Target -notlike "*$build") { throw 'Current junction points to wrong release' }
    }
    if ($IdentityProbe) {
        # The app reports the fork-build.json beside its own executable. Launched through the
        # current junction like the Start Menu shortcut, it must see the release behind it.
        $probe = Join-Path $root 'current\identity-probe.exe'
        Copy-Item -LiteralPath $IdentityProbe $probe
        $env:HERMES_FORK_BUILD_ID = '20200101.0000-ffffffffffff'
        try { $reported = (& $probe installed-id | Out-String).Trim() }
        finally { Remove-Item Env:HERMES_FORK_BUILD_ID; Remove-Item -LiteralPath $probe -Force }
        if ($reported -ne '20261208.1201-aaaaaaaaaaaa') { throw "Installed binary reported build '$reported'" }
        $checks = 8
    } else { $checks = 7 }
    $previous = (Get-Item (Join-Path $root 'previous')).Target
    if ($previous -notlike '*1200-aaaaaaaaaaaa') { throw 'Previous release not retained' }
    $manifest.assets.'win32-x64-gpui'.sha256 = '0' * 64
    $manifest | ConvertTo-Json -Depth 5 | Set-Content $json
    try { & $installer -Root $root -ManifestPath $json -ArchivePath $zip -NoLaunch -NoShortcut; throw 'Expected checksum failure' }
    catch { if ($_.Exception.Message -ne 'Native archive checksum or size mismatch') { throw } }
    if ((Get-Item (Join-Path $root 'current')).Target -notlike '*1201-aaaaaaaaaaaa') { throw 'Bad checksum changed current release' }
    & $installer -Root $root -Rollback -NoLaunch -NoShortcut
    if ((Get-Item (Join-Path $root 'current')).Target -notlike '*1200-aaaaaaaaaaaa') { throw 'Rollback did not restore old release' }
    if ((Get-Content -LiteralPath $lockPath) -ne 'abandoned legacy marker') { throw 'An install replaced the lock file' }
    # Exercise the same transaction with an injected shortcut/restart failure.
    . $installer -Root $root
    $stage = Join-Path $temp 'transaction'
    New-Item -ItemType Directory $stage | Out-Null
    $before = Get-GpuiLink (Join-Path $root 'current')
    $older = Get-GpuiLink (Join-Path $root 'previous')
    try { Switch-GpuiRelease $root $older $stage { throw 'injected restart failure' }; throw 'Expected failure' }
    catch { if ($_.Exception.Message -ne 'injected restart failure') { throw } }
    if ((Get-GpuiLink (Join-Path $root 'current')) -ne $before -or (Get-GpuiLink (Join-Path $root 'previous')) -ne $older) { throw 'Failed restart did not restore both pointers' }
    if ((Get-Content (Join-Path $electron 'sentinel')) -ne 'Electron stays unchanged') { throw 'Electron install changed' }
    # Migration: an install from before the rename is retired only for the default root, and only
    # once nothing runs from it. Electron's sibling and the new root are never touched.
    $legacy = Join-Path $temp 'Hermes-Fork\gpui'
    $legacyRelease = Join-Path $legacy 'releases\20261201.0900-bbbbbbbbbbbb'
    New-Item -ItemType Directory -Force $legacyRelease | Out-Null
    Set-Content (Join-Path $legacyRelease 'marker') 'old release'
    New-Item -ItemType Junction -Path (Join-Path $legacy 'current') -Target $legacyRelease | Out-Null
    $savedLocal = $env:LOCALAPPDATA
    $env:LOCALAPPDATA = $temp
    try {
        Remove-GpuiLegacyRoot (Join-Path $temp 'custom-root')
        if (!(Test-Path -LiteralPath $legacy)) { throw 'A custom root retired the legacy install' }
        Remove-GpuiLegacyRoot $root
    } finally { $env:LOCALAPPDATA = $savedLocal }
    if (Test-Path -LiteralPath $legacy) { throw 'Legacy install was not retired' }
    if (Test-Path -LiteralPath (Join-Path $temp 'Hermes-Fork\gpui.retired')) { throw 'Retired tree was left behind' }
    if (!(Test-Path -LiteralPath (Join-Path $root 'current\hermes-desktop-gpui.exe'))) { throw 'Retiring legacy touched the new install' }
    if ((Get-Content (Join-Path $electron 'sentinel')) -ne 'Electron stays unchanged') { throw 'Electron install changed by migration' }
    $checks += 3
    Write-Output "PASS: install, update, checksum refusal, rollback, failed restart recovery, Electron isolation, legacy lock recovery, legacy root retirement$(if ($IdentityProbe) { ', runtime build id' }) ($checks checks); no GUI launch"
} finally { Remove-Item -LiteralPath $temp -Recurse -Force }

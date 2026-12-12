# Per-user native Pantheon bootstrap. No administrator privileges or Python needed.
[CmdletBinding()]
param(
    # Empty means: the feed of the channel below (PANTHEON_CHANNEL, else this script's own default).
    [string]$Feed = '',
    [string]$Root = (Join-Path $env:LOCALAPPDATA 'Hermes-Fork\gpui'),
    [string]$ManifestPath,
    [string]$ArchivePath,
    [switch]$NoLaunch,
    [switch]$NoShortcut,
    [switch]$Rollback
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Get-GpuiLink([string]$Pointer) {
    $item = Get-Item -LiteralPath $Pointer -Force -ErrorAction SilentlyContinue
    if (!$item) { return $null }
    if ($item.LinkType -ne 'Junction') { throw "Refusing non-junction $Pointer" }
    return [string]@($item.Target)[0]
}

function Set-GpuiLink([string]$Pointer, [string]$Target, [string]$Helper, [string]$Stage) {
    $old = Get-GpuiLink $Pointer
    if (!$Target) {
        if ($old) { [IO.Directory]::Delete($Pointer) }
        return
    }
    $candidate = Join-Path $Stage ([Guid]::NewGuid().ToString())
    New-Item -ItemType Junction -Path $candidate -Target $Target | Out-Null
    try {
        if ($old) {
            & $Helper $candidate $Pointer
            if ($LASTEXITCODE -ne 0) { throw 'Could not switch native junction' }
        } else { [IO.Directory]::Move($candidate, $Pointer) }
    } finally {
        if (Get-Item -LiteralPath $candidate -Force -ErrorAction SilentlyContinue) { [IO.Directory]::Delete($candidate) }
    }
}

function Switch-GpuiRelease([string]$InstallRoot, [string]$Release, [string]$Stage, [scriptblock]$After) {
    $current = Join-Path $InstallRoot 'current'
    $previous = Join-Path $InstallRoot 'previous'
    $old = Get-GpuiLink $current
    $older = Get-GpuiLink $previous
    $helper = Join-Path $Release 'fork-junction.exe'
    if ($old -eq $Release) { & $After; return }
    try {
        if ($old) { Set-GpuiLink $previous $old $helper $Stage }
        Set-GpuiLink $current $Release $helper $Stage
        & $After
    } catch {
        $failure = $_
        try { Set-GpuiLink $current $old $helper $Stage }
        finally { Set-GpuiLink $previous $older $helper $Stage }
        throw $failure
    }
}

# Dot sourcing exposes the transaction for isolated runner tests only.
if ($MyInvocation.InvocationName -eq '.') { return }

[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
# publish-release rewrites the default below to the channel a copy of this script was published on.
$Channel = if ($env:PANTHEON_CHANNEL) { $env:PANTHEON_CHANNEL } else { 'stable' } # default-channel
if ($Channel -cne 'stable' -and $Channel -cne 'beta') { throw 'PANTHEON_CHANNEL must be stable or beta' }
if (!$Feed) {
    $Feed = if ($Channel -ceq 'beta') { 'https://github.com/strnadchristopher/Pantheon/releases/download/channel-beta/latest.json' }
        else { 'https://github.com/strnadchristopher/Pantheon/releases/latest/download/latest.json' }
}
New-Item -ItemType Directory -Force -Path (Join-Path $Root 'releases') | Out-Null
$lockPath = Join-Path $Root '.update-lock'
$lock = [IO.File]::Open($lockPath, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
$stage = Join-Path $Root ('.stage-' + [Guid]::NewGuid().ToString())
try {
    New-Item -ItemType Directory -Path $stage | Out-Null
    if ($Rollback) {
        $destination = Get-GpuiLink (Join-Path $Root 'previous')
        if (!$destination) { throw 'No previous native release is available' }
    } else {
        $manifest = if ($ManifestPath) { Get-Content -LiteralPath $ManifestPath -Raw | ConvertFrom-Json }
            else { Invoke-RestMethod -Uri $Feed -TimeoutSec 30 }
        $build = [string]$manifest.buildId
        $commit = [string]$manifest.commit
        if ($build -cnotmatch '^\d{8}\.\d{4}-[a-f0-9]{7,40}$' -or $commit -cnotmatch '^[a-f0-9]{40}$' -or !$commit.StartsWith($build.Split('-')[1])) {
            throw 'Invalid native release identity'
        }
        [DateTime]::ParseExact($build.Split('-')[0], 'yyyyMMdd.HHmm', [Globalization.CultureInfo]::InvariantCulture) | Out-Null
        $asset = $manifest.assets.'win32-x64-gpui'
        $expected = "Hermes-gpui-$build-win32-x64.zip"
        if ($asset.name -cne $expected -or $asset.url -notmatch '^https://' -or $asset.sha256 -cnotmatch '^[a-f0-9]{64}$' -or [long]$asset.size -le 0 -or [long]$asset.size -gt 2147483648) {
            throw 'Invalid Windows native archive'
        }
        $archive = Join-Path $stage 'download.zip'
        if ($ArchivePath) { Copy-Item -LiteralPath $ArchivePath $archive }
        else { Invoke-WebRequest -UseBasicParsing -Uri $asset.url -OutFile $archive -TimeoutSec 600 }
        if ((Get-Item -LiteralPath $archive).Length -ne [long]$asset.size -or (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant() -cne $asset.sha256) {
            throw 'Native archive checksum or size mismatch'
        }
        $unpacked = Join-Path $stage 'unpacked'
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $zip = [IO.Compression.ZipFile]::OpenRead($archive)
        try {
            $total = 0L
            $names = @{}
            if ($zip.Entries.Count -gt 4096) { throw 'Too many archive members' }
            foreach ($entry in $zip.Entries) {
                $name = $entry.FullName
                if ($name -match '(^[/\\]|\\|:|(^|/)\.\.?(/|$)|[. ](/|$))' -or $names.ContainsKey($name) -or (($entry.ExternalAttributes -shr 16) -band 61440) -eq 40960) {
                    throw 'Unsafe native archive member'
                }
                $names[$name] = $true
                $total += $entry.Length
                if ($total -gt 2147483648) { throw 'Extracted native archive too large' }
            }
        } finally { $zip.Dispose() }
        [IO.Compression.ZipFile]::ExtractToDirectory($archive, $unpacked)
        $identity = Get-Content -LiteralPath (Join-Path $unpacked 'fork-build.json') -Raw | ConvertFrom-Json
        if ($identity.buildId -cne $build -or $identity.commit -cne $commit) { throw 'Native archive identity mismatch' }
        foreach ($name in @('hermes-desktop-gpui.exe', 'fork-junction.exe', 'shortcut.ps1')) {
            if (!(Test-Path -LiteralPath (Join-Path $unpacked $name) -PathType Leaf)) { throw "Incomplete native archive: $name" }
        }
        $destination = Join-Path $Root "releases\$build"
        # Never trust or overwrite a partially installed directory on retry.
        if (Test-Path -LiteralPath $destination) { throw 'Release already exists; use its current shortcut or remove the unused release before retrying' }
        [IO.Directory]::Move($unpacked, $destination)
    }
    Switch-GpuiRelease $Root $destination $stage {
        if (!$NoShortcut) {
            $env:PANTHEON_GPUI_ROOT = $Root
            & (Join-Path $destination 'shortcut.ps1')
        }
        if (!$NoLaunch) { Start-Process -FilePath (Join-Path $Root 'current\hermes-desktop-gpui.exe') }
    }
    Write-Output "Pantheon native installed at $destination"
} finally {
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    $lock.Dispose()
    Remove-Item -LiteralPath $lockPath -Force
}

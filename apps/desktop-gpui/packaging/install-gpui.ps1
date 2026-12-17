# Per-user native Pantheon bootstrap. No administrator privileges or Python needed.
[CmdletBinding()]
param(
    # Empty uses the feed of the channel below (PANTHEON_CHANNEL, else this script's default).
    [string]$Feed = '',
    [string]$Root = (Join-Path $env:LOCALAPPDATA 'Pantheon\gpui'),
    [string]$ManifestPath,
    [string]$ArchivePath,
    [switch]$NoLaunch,
    [switch]$NoShortcut,
    [switch]$Rollback
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Get-GpuiLink([string]$Pointer) {
    try { $item = Get-Item -LiteralPath $Pointer -Force -ErrorAction Stop }
    catch [System.Management.Automation.ItemNotFoundException] { return $null }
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

function Open-GpuiUpdateLock([string]$InstallRoot) {
    # The native updater uses the same stable path and exclusive share mode.
    $path = Join-Path $InstallRoot '.update-lock'
    try {
        return [IO.File]::Open($path, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::Write, [IO.FileShare]::None)
    } catch {
        $code = $_.Exception.GetBaseException().HResult -band 0xffff
        if ($code -in @(32, 33)) {
            throw 'Another Pantheon install or update is running. Try again when it finishes.'
        }
        throw
    }
}

function Get-GpuiFullPath([string]$Path) {
    # Junction targets and process paths can use Win32 or NT path prefixes.
    if ($Path.StartsWith('\\?\UNC\', [StringComparison]::OrdinalIgnoreCase) -or
        $Path.StartsWith('\??\UNC\', [StringComparison]::OrdinalIgnoreCase)) {
        $Path = '\\' + $Path.Substring(8)
    } elseif ($Path.StartsWith('\\?\') -or $Path.StartsWith('\??\')) {
        $Path = $Path.Substring(4)
    }
    if ($Path -notmatch '^(?:[a-z]:[\\/]|\\\\[^\\])') { throw "Expected an absolute Windows path: $Path" }
    return [IO.Path]::GetFullPath($Path)
}

function Assert-GpuiInstallIdle([string]$InstallRoot) {
    $comparison = [StringComparison]::OrdinalIgnoreCase
    $rootPrefix = (Get-GpuiFullPath $InstallRoot).TrimEnd('\') + '\'
    # An executable launched through current may be reported under its release target.
    $target = Get-GpuiLink (Join-Path $InstallRoot 'current')
    if ($target -and !(Get-GpuiFullPath $target).StartsWith($rootPrefix, $comparison)) {
        throw "Cannot verify the current Pantheon junction is inside '$InstallRoot'. Check the install path and retry."
    }
    $filter = "Name = 'hermes-desktop-gpui.exe' OR Name = 'fork-junction.exe'"
    try { $processes = Get-CimInstance -ClassName Win32_Process -Filter $filter -ErrorAction Stop }
    catch { throw "Cannot check whether Pantheon is running for '$InstallRoot'. Close Pantheon, let any updater finish, and retry. $($_.Exception.Message)" }
    foreach ($process in $processes) {
        try { $path = Get-GpuiFullPath $process.ExecutablePath }
        catch { throw "Cannot verify the install path for $($process.Name) (PID $($process.ProcessId)). Close Pantheon, let any updater finish, and retry." }
        if ($path.StartsWith($rootPrefix, $comparison)) {
            throw "Pantheon is still running from '$InstallRoot' ($($process.Name), PID $($process.ProcessId)). Quit Pantheon, let any updater finish, and retry."
        }
    }
}

function Remove-GpuiLegacyRoot([string]$InstallRoot) {
    # Installs made before the Pantheon rename live in Hermes-Fork\gpui. Once the new root works, retire
    # that tree. Only for the default root, only a real directory, and only when nothing runs from it:
    # the directory is renamed first (atomic, fails untouched if a file is in use) and pointers are
    # removed before the recursive delete so a junction is never followed.
    $default = Get-GpuiFullPath (Join-Path $env:LOCALAPPDATA 'Pantheon\gpui')
    if ((Get-GpuiFullPath $InstallRoot) -ine $default) { return }
    $legacy = Join-Path $env:LOCALAPPDATA 'Hermes-Fork\gpui'
    $item = Get-Item -LiteralPath $legacy -Force -ErrorAction SilentlyContinue
    if (!$item -or !$item.PSIsContainer -or $item.LinkType) { return }
    $retired = Join-Path (Split-Path -Parent $legacy) 'gpui.retired'
    try {
        Assert-GpuiInstallIdle $legacy
        [IO.Directory]::Move($legacy, $retired)
    } catch {
        Write-Warning "Left the previous Pantheon install in '$legacy': $($_.Exception.Message)"
        return
    }
    foreach ($pointer in @('current', 'previous')) {
        try { [IO.Directory]::Delete((Join-Path $retired $pointer)) } catch { }
    }
    Remove-Item -LiteralPath $retired -Recurse -Force -ErrorAction SilentlyContinue
}

# Dot sourcing exposes the transaction for isolated runner tests only.
if ($MyInvocation.InvocationName -eq '.') { return }

[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
# publish-release rewrites this default to beta in the copy it publishes on channel-beta.
$Channel = if ($env:PANTHEON_CHANNEL) { $env:PANTHEON_CHANNEL } else { 'stable' } # default-channel
if ($Channel -cne 'stable' -and $Channel -cne 'beta') { throw 'PANTHEON_CHANNEL must be stable or beta' }
if (!$Feed) {
    $Feed = if ($Channel -ceq 'beta') { 'https://github.com/strnadchristopher/Pantheon/releases/download/channel-beta/latest.json' }
        else { 'https://github.com/strnadchristopher/Pantheon/releases/latest/download/latest.json' }
}
$Root = Get-GpuiFullPath ($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Root))
New-Item -ItemType Directory -Force -Path $Root | Out-Null
$stage = Join-Path $Root ('.stage-' + [Guid]::NewGuid().ToString())
$lock = Open-GpuiUpdateLock $Root
try {
    Assert-GpuiInstallIdle $Root
    New-Item -ItemType Directory -Force -Path (Join-Path $Root 'releases') | Out-Null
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
    if (!$Rollback) { Remove-GpuiLegacyRoot $Root }
} finally {
    try {
        if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    } finally { $lock.Dispose() }
}

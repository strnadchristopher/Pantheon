$ErrorActionPreference = 'Stop'
$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut((Join-Path ([Environment]::GetFolderPath('Programs')) 'Pantheon.lnk'))
# "Use Electron app instead" keeps both apps installed and flips this one launcher.
$electron = Join-Path (Split-Path -Parent $env:PANTHEON_GPUI_ROOT) 'current\Hermes.exe'
$preference = Join-Path (Split-Path -Parent $env:PANTHEON_GPUI_ROOT) 'frontend'
$wantElectron = (Test-Path -LiteralPath $preference) -and ((Get-Content -LiteralPath $preference -Raw).Trim() -eq 'electron') -and (Test-Path -LiteralPath $electron)
if ($wantElectron) {
    $shortcut.TargetPath = $electron
    $shortcut.WorkingDirectory = Split-Path -Parent $electron
} else {
    $shortcut.TargetPath = Join-Path $env:PANTHEON_GPUI_ROOT 'current\hermes-desktop-gpui.exe'
    $shortcut.WorkingDirectory = Join-Path $env:PANTHEON_GPUI_ROOT 'current'
}
$shortcut.IconLocation = $shortcut.TargetPath + ',0'
$shortcut.Save()

$ErrorActionPreference = 'Stop'
$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut((Join-Path ([Environment]::GetFolderPath('Programs')) 'Pantheon.lnk'))
$shortcut.TargetPath = Join-Path $env:PANTHEON_GPUI_ROOT 'current\hermes-desktop-gpui.exe'
$shortcut.WorkingDirectory = Join-Path $env:PANTHEON_GPUI_ROOT 'current'
$shortcut.IconLocation = $shortcut.TargetPath + ',0'
$shortcut.Save()

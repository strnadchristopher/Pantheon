$ErrorActionPreference = 'Stop'
$shell = New-Object -ComObject WScript.Shell
$link = Join-Path ([Environment]::GetFolderPath('Programs')) 'Pantheon.lnk'
# Start fresh so an AppUserModelID stamped for one frontend never sticks to the other.
if (Test-Path -LiteralPath $link) { Remove-Item -LiteralPath $link -Force }
$shortcut = $shell.CreateShortcut($link)
# "Use Electron app instead" keeps both apps installed and flips this one launcher.
# The GPUI root is <LocalAppData>\Pantheon\gpui, or the pre-rename Hermes-Fork\gpui until an update
# moves it. A separately installed Electron build always lives in Hermes-Fork.
$base = Split-Path -Parent $env:PANTHEON_GPUI_ROOT
$legacyBase = Join-Path (Split-Path -Parent $base) 'Hermes-Fork'
$electron = Join-Path $legacyBase 'current\Hermes.exe'
$preference = Join-Path $base 'frontend'
if (!(Test-Path -LiteralPath $preference) -and (Test-Path -LiteralPath (Join-Path $legacyBase 'frontend'))) {
    $preference = Join-Path $legacyBase 'frontend'
}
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
if (!$wantElectron) {
    # A missing ID only splits the taskbar button; never fail an install or update over it.
    try {
        # Must match APP_USER_MODEL_ID in src/windows_identity.rs.
        $appId = 'ai.nous.hermes.gpui'
        if (-not ('PantheonShortcut' -as [type])) {
            Add-Type -TypeDefinition '
using System;
using System.Runtime.InteropServices;
public static class PantheonShortcut {
    [ComImport, Guid("00021401-0000-0000-C000-000000000046")] class ShellLink {}
    [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("0000010b-0000-0000-C000-000000000046")]
    interface IPersistFile {
        void GetClassID(out Guid id);
        [PreserveSig] int IsDirty();
        void Load([MarshalAs(UnmanagedType.LPWStr)] string path, uint mode);
        void Save([MarshalAs(UnmanagedType.LPWStr)] string path, [MarshalAs(UnmanagedType.Bool)] bool remember);
        void SaveCompleted([MarshalAs(UnmanagedType.LPWStr)] string path);
        void GetCurFile([MarshalAs(UnmanagedType.LPWStr)] out string path);
    }
    [StructLayout(LayoutKind.Sequential)] struct PropertyKey { public Guid Format; public uint Id; }
    // PROPVARIANT: the type tag, then the string pointer at offset 8 (24 bytes covers x64).
    [StructLayout(LayoutKind.Explicit)] struct PropVariant {
        [FieldOffset(0)] public ushort Type;
        [FieldOffset(8)] public IntPtr Pointer;
        [FieldOffset(16)] public long Reserved;
    }
    [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99")]
    interface IPropertyStore {
        void GetCount(out uint count);
        void GetAt(uint index, out PropertyKey key);
        void GetValue(ref PropertyKey key, out PropVariant value);
        void SetValue(ref PropertyKey key, ref PropVariant value);
        void Commit();
    }
    [DllImport("ole32.dll")] static extern int PropVariantClear(ref PropVariant value);
    const ushort VT_LPWSTR = 31;
    static PropertyKey AppUserModelId() {
        return new PropertyKey { Format = new Guid("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3"), Id = 5 };
    }
    // System.AppUserModel.ID on the .lnk; the window sets the same ID, so a pin of this shortcut
    // and the running window share one taskbar button regardless of which release is current.
    public static string SetAppId(string path, string id) {
        object link = new ShellLink();
        try {
            var file = (IPersistFile)link;
            file.Load(path, 2); // STGM_READWRITE
            var store = (IPropertyStore)link;
            var key = AppUserModelId();
            var value = new PropVariant { Type = VT_LPWSTR, Pointer = Marshal.StringToCoTaskMemUni(id) };
            try { store.SetValue(ref key, ref value); store.Commit(); }
            finally { PropVariantClear(ref value); }
            file.Save(path, true);
            PropVariant read;
            store.GetValue(ref key, out read);
            try { return read.Type == VT_LPWSTR ? Marshal.PtrToStringUni(read.Pointer) : null; }
            finally { PropVariantClear(ref read); }
        } finally { Marshal.ReleaseComObject(link); }
    }
}
'
        }
        $stamped = [PantheonShortcut]::SetAppId($link, $appId)
        if ($stamped -cne $appId) { throw 'the shortcut did not keep it' }
        Write-Output "Pantheon AppUserModelID: $stamped"
    } catch { Write-Warning "Could not set the Pantheon shortcut AppUserModelID: $($_.Exception.Message)" }
}

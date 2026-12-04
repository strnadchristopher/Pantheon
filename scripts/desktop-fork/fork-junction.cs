// MoveFileEx cannot replace an existing directory junction. Update its reparse
// record in one NTFS operation so current is always a usable directory path.
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

static class ForkJunction {
    const uint OpenReparsePoint = 0x00200000;
    const uint BackupSemantics = 0x02000000;
    const uint GetReparsePoint = 0x000900a8;
    const uint SetReparsePoint = 0x000900a4;
    const uint MountPointTag = 0xa0000003;

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern SafeFileHandle CreateFile(string name, uint access, uint share, IntPtr security,
        uint disposition, uint flags, IntPtr template);

    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool DeviceIoControl(SafeFileHandle file, uint code, byte[] input, int inputSize,
        byte[] output, int outputSize, out int returned, IntPtr overlapped);

    static SafeFileHandle Open(string name, uint access) {
        var file = CreateFile(name, access, 7, IntPtr.Zero, 3, OpenReparsePoint | BackupSemantics, IntPtr.Zero);
        if (file.IsInvalid) throw new Win32Exception();
        return file;
    }

    static int Main(string[] args) {
        try {
            using (var source = Open(args[0], 0x80000000))
            using (var target = Open(args[1], 0x40000000)) {
                byte[] data = new byte[16384];
                int size, ignored;
                if (!DeviceIoControl(source, GetReparsePoint, null, 0, data, data.Length, out size, IntPtr.Zero))
                    throw new Win32Exception();
                if (BitConverter.ToUInt32(data, 0) != MountPointTag) throw new InvalidOperationException("Expected a junction.");
                if (!DeviceIoControl(target, SetReparsePoint, data, size, null, 0, out ignored, IntPtr.Zero))
                    throw new Win32Exception();
            }
            return 0;
        } catch (Exception error) {
            Console.Error.WriteLine(error.Message);
            return 1;
        }
    }
}

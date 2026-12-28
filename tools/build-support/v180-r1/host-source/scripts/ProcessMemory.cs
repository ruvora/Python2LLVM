using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

namespace PyrustcBench {
    public static class ProcessMemory {
        [StructLayout(LayoutKind.Sequential)]
        private struct Counters {
            public uint Size;
            public uint PageFaults;
            public UIntPtr PeakWorkingSet;
            public UIntPtr WorkingSet;
            public UIntPtr PeakPagedPool;
            public UIntPtr PagedPool;
            public UIntPtr PeakNonPagedPool;
            public UIntPtr NonPagedPool;
            public UIntPtr Pagefile;
            public UIntPtr PeakPagefile;
            public UIntPtr PrivateUsage;
        }
        [DllImport("psapi.dll", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool GetProcessMemoryInfo(IntPtr process, ref Counters counters, uint size);

        // A retained process handle keeps the peak counters available after exit.
        // .NET's ProcessInfo lookup loses short-lived processes after they exit.
        public static ulong PeakWorkingSet(IntPtr process) {
            var counters = new Counters();
            counters.Size = (uint)Marshal.SizeOf<Counters>();
            if (!GetProcessMemoryInfo(process, ref counters, counters.Size))
                throw new Win32Exception(Marshal.GetLastWin32Error());
            return counters.PeakWorkingSet.ToUInt64();
        }
    }
}

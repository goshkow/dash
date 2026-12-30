# Run with powershell -NoProfile -File scripts/test-tray-relaunch.ps1 -Binary <path-to-DASH.exe>
param([Parameter(Mandatory = $true)][string]$Binary)

$ErrorActionPreference = 'Stop'
$exe = Get-Item -LiteralPath $Binary
if ($exe.PSIsContainer -or $exe.Extension -ne '.exe') { throw 'Expected a DASH executable.' }

Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class DashTrayRelaunch {
    const string User = "user32.dll", Kernel = "kernel32.dll";
    const string Main = "DASH.Launcher.MainWindow.6ee008ff", Ready = "DASH.Launcher.PlayTicket.v1.6ee008ff";
    const string Tray = "DASH.Launcher.Tray.6ee008ff";
    static readonly IntPtr None = IntPtr.Zero;

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct Startup {
        public int size;
        public IntPtr reserved;
        public string desktop;
        public IntPtr title;
        public uint x, y, width, height, cols, rows, fill, flags;
        public ushort show, bytes;
        public IntPtr data, input, output, error;
    }
    struct Child { public IntPtr process, thread; public uint pid, tid; }
    struct Message {
        public IntPtr window;
        public uint id;
        public IntPtr wp, lp;
        public uint time, x, y, reserved;
    }

    [DllImport(Kernel)] static extern uint GetCurrentThreadId();
    [DllImport(Kernel)] static extern bool CloseHandle(IntPtr handle);
    [DllImport(Kernel)] static extern uint WaitForSingleObject(IntPtr handle, uint ms);
    [DllImport(Kernel)] static extern bool TerminateProcess(IntPtr process, uint exit);
    [DllImport(Kernel, SetLastError=true)] static extern bool GetExitCodeProcess(IntPtr process, out uint exit);
    [DllImport(Kernel, CharSet=CharSet.Unicode, SetLastError=true)]
    static extern IntPtr CreateMutex(IntPtr security, bool owner, string name);
    [DllImport(Kernel, CharSet=CharSet.Unicode, SetLastError=true)]
    static extern bool CreateProcess(string app, StringBuilder cmd, IntPtr ps, IntPtr ts, bool inherit,
        uint flags, IntPtr env, string cwd, ref Startup startup, out Child child);
    [DllImport(User)] static extern IntPtr GetThreadDesktop(uint tid);
    [DllImport(User)] static extern bool CloseDesktop(IntPtr desktop);
    [DllImport(User, SetLastError=true)] static extern bool SetThreadDesktop(IntPtr desktop);
    [DllImport(User, CharSet=CharSet.Unicode, SetLastError=true)]
    static extern IntPtr CreateDesktop(string name, string device, IntPtr mode, uint flags, uint access, IntPtr security);
    [DllImport(User, CharSet=CharSet.Unicode, SetLastError=true)]
    static extern bool GetUserObjectInformation(IntPtr handle, int index, StringBuilder value, uint bytes, out uint needed);
    [DllImport(User, CharSet=CharSet.Unicode, SetLastError=true)]
    static extern IntPtr CreateWindowEx(uint ex, string cls, string title, uint style, int x, int y, int w, int h,
        IntPtr parent, IntPtr menu, IntPtr instance, IntPtr param);
    [DllImport(User, CharSet=CharSet.Unicode, SetLastError=true)] static extern uint RegisterWindowMessage(string name);
    [DllImport(User, CharSet=CharSet.Unicode, SetLastError=true)] static extern bool SetProp(IntPtr hwnd, string key, IntPtr value);
    [DllImport(User, CharSet=CharSet.Unicode)] static extern IntPtr RemoveProp(IntPtr hwnd, string key);
    [DllImport(User, CharSet=CharSet.Unicode)] static extern bool PeekMessage(out Message msg, IntPtr hwnd, uint min, uint max, uint remove);
    [DllImport(User)] static extern bool ShowWindow(IntPtr hwnd, int cmd);
    [DllImport(User)] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport(User)] static extern bool DestroyWindow(IntPtr hwnd);

    static void Check(bool success) {
        if (!success) throw new Win32Exception(Marshal.GetLastWin32Error());
    }

    static void Launch(string exe, string desktop, IntPtr hwnd, bool ticket) {
        uint restore = RegisterWindowMessage("DASH.Restore.v1.6ee008ff");
        uint play = RegisterWindowMessage("DASH.PlayTicket.v1.6ee008ff");
        Check(restore != 0 && play != 0);
        ShowWindow(hwnd, 0); // SW_HIDE
        Check(SetProp(hwnd, Tray, hwnd));
        if (IsWindowVisible(hwnd)) throw new Exception("Fixture must start hidden.");

        var startup = new Startup { size = Marshal.SizeOf(typeof(Startup)), desktop = desktop };
        var cmd = new StringBuilder("\"" + exe + "\"");
        if (ticket) cmd.Append(" --play 00000000000000000000000000000001");
        Child child;
        Check(CreateProcess(exe, cmd, None, None, false, 0x08000000, None, null, ref startup, out child));
        CloseHandle(child.thread);
        bool done = false, restored = false;
        try {
            var elapsed = Stopwatch.StartNew();
            do {
                uint wait = WaitForSingleObject(child.process, 10);
                Check(wait == 0 || wait == 258);
                done = wait == 0;
                Message msg;
                // Only registered messages. A newly visible STATIC continuously
                // receives WM_PAINT until its update region is validated.
                while (PeekMessage(out msg, hwnd, 0xC000, 0xFFFF, 1)) {
                    if (msg.id == play) throw new Exception("Ticket delivered to a different executable.");
                    if (msg.id != restore) continue;
                    if (ticket) throw new Exception("Ticket restored a different executable.");
                    ShowWindow(hwnd, 4); // SW_SHOWNOACTIVATE
                    if (!restored) Check(RemoveProp(hwnd, Tray) == hwnd);
                    restored = true;
                }
                if (!done && elapsed.ElapsedMilliseconds > 10000) throw new TimeoutException("DASH did not exit.");
            } while (!done);
            uint exit;
            Check(GetExitCodeProcess(child.process, out exit));
            if (ticket ? (exit == 0 || exit >= 0x80000000 || IsWindowVisible(hwnd))
                       : (exit != 0 || !restored || !IsWindowVisible(hwnd)))
                throw new Exception("Unexpected relaunch result. ticket=" + ticket + " restored=" + restored + " exit=" + exit);
        } finally {
            if (!done && TerminateProcess(child.process, 1)) WaitForSingleObject(child.process, 2000);
            CloseHandle(child.process);
        }
    }

    static void Exercise(string exe) {
        string name = "DashTrayQA-" + Guid.NewGuid().ToString("N");
        uint tid = GetCurrentThreadId();
        IntPtr previous = GetThreadDesktop(tid), hwnd = None, mutex = None;
        Check(previous != None);
        // DESKTOP_READOBJECTS | CREATEWINDOW | ENUMERATE | WRITEOBJECTS. Never switch desktops.
        IntPtr desktop = CreateDesktop(name, null, None, 0, 0xC3, None);
        Check(desktop != None);
        try {
            Check(SetThreadDesktop(desktop));
            var actual = new StringBuilder(128);
            uint needed;
            Check(GetUserObjectInformation(GetThreadDesktop(tid), 2, actual, 256, out needed));
            if (actual.ToString() != name) throw new Exception("Private desktop mismatch.");
            // Hold a reference only. The other process must follow the existing-instance path.
            mutex = CreateMutex(None, false, @"Local\DASH.Launcher.6ee008ff");
            Check(mutex != None);
            hwnd = CreateWindowEx(0x08000080, "STATIC", null, 0x80000000, 0, 0, 100, 100, None, None, None, None);
            Check(hwnd != None && SetProp(hwnd, Main, hwnd) && SetProp(hwnd, Ready, hwnd));
            Launch(exe, name, hwnd, false);
            Launch(exe, name, hwnd, true);
        } finally {
            if (hwnd != None) {
                RemoveProp(hwnd, Tray);
                RemoveProp(hwnd, Ready);
                RemoveProp(hwnd, Main);
                DestroyWindow(hwnd);
            }
            if (mutex != None) CloseHandle(mutex);
            SetThreadDesktop(previous);
            CloseDesktop(desktop);
        }
    }

    public static void Run(string exe) {
        Exception failure = null;
        var thread = new Thread(() => {
            try { Exercise(exe); } catch (Exception e) { failure = e; }
        });
        thread.Start();
        thread.Join();
        if (failure != null) throw failure;
    }
}
'@

[DashTrayRelaunch]::Run($exe.FullName)
Write-Output 'PASS: plain relaunch restored the hidden window. Cross-executable --play was rejected.'

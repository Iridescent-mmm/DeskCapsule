using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;

internal static class Watchdog {
    static readonly string Exe = CanonicalPath(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "DeskCapsule.exe"));
    static readonly string Root = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "com.deskcapsule.desktop");
    static readonly int Session = Process.GetCurrentProcess().SessionId;
    static readonly Queue<long> Attempts = new Queue<long>();
    static readonly Stopwatch Clock = Stopwatch.StartNew();

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern uint GetLongPathNameW(string shortPath, System.Text.StringBuilder longPath, uint bufferLength);

    static string CanonicalPath(string path) {
        try {
            var full = Path.GetFullPath(path);
            var sb = new System.Text.StringBuilder(1024);
            uint n = GetLongPathNameW(full, sb, (uint)sb.Capacity);
            if (n > 0 && n < sb.Capacity) return sb.ToString();
            return full;
        } catch {
            return path;
        }
    }

    [DllImport("user32.dll")]
    static extern int GetSystemMetrics(int index);

    static void Log(string message) {
        try {
            var file = Path.Combine(Root, "watchdog.log");
            if (File.Exists(file) && new FileInfo(file).Length > 262144)
                File.WriteAllText(file, "");
            File.AppendAllText(file, DateTimeOffset.Now.ToString("o") + " " + message + Environment.NewLine);
        } catch (IOException) {} catch (UnauthorizedAccessException) {}
    }

    static string Token() {
        var path = Path.Combine(Root, "session.lock");
        if (!File.Exists(path)) return null;
        using (var stream = File.Open(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
        using (var reader = new StreamReader(stream)) {
            reader.ReadLine();
            var line = reader.ReadLine();
            return line != null && line.StartsWith("session=", StringComparison.Ordinal) ? line.Substring(8) : null;
        }
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool QueryFullProcessImageNameW(IntPtr hProcess, uint flags, System.Text.StringBuilder text, ref int size);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool CloseHandle(IntPtr handle);

    static bool Matches(Process p) {
        if (p.SessionId != Session) return false;
        IntPtr h = OpenProcess(0x1000 /*PROCESS_QUERY_LIMITED_INFORMATION*/, false, p.Id);
        if (h != IntPtr.Zero) {
            try {
                var sb = new System.Text.StringBuilder(1024);
                int len = sb.Capacity;
                if (QueryFullProcessImageNameW(h, 0, sb, ref len)) {
                    return String.Equals(sb.ToString(), Exe, StringComparison.OrdinalIgnoreCase);
                }
            } finally { CloseHandle(h); }
        }
        try {
            return String.Equals(p.MainModule.FileName, Exe, StringComparison.OrdinalIgnoreCase);
        } catch {
            return false;
        }
    }

    static bool Budget() {
        while (Attempts.Count > 0 && Clock.ElapsedMilliseconds - Attempts.Peek() >= 300000)
            Attempts.Dequeue();
        return Attempts.Count < 3;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct Point { public int X, Y; }
    delegate bool Visit(IntPtr hwnd, IntPtr arg);
    [DllImport("user32")] static extern bool EnumWindows(Visit visit, IntPtr arg);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out int id);
    [DllImport("user32", CharSet=CharSet.Unicode)] static extern IntPtr GetProp(IntPtr hwnd, string key);
    [DllImport("user32", CharSet=CharSet.Unicode)] static extern bool SetProp(IntPtr hwnd, string key, IntPtr value);
    [DllImport("user32", CharSet=CharSet.Unicode)] static extern IntPtr RemoveProp(IntPtr hwnd, string key);
    [DllImport("user32")] static extern IntPtr SendMessageTimeoutW(IntPtr hwnd, uint msg, IntPtr w, IntPtr l, uint flags, uint timeout, out IntPtr result);
    [DllImport("user32")] static extern bool ClientToScreen(IntPtr hwnd, ref Point point);
    [DllImport("user32")] static extern IntPtr WindowFromPoint(Point point);
    [DllImport("user32")] static extern IntPtr GetAncestor(IntPtr hwnd, uint flags);
    [DllImport("user32")] static extern IntPtr GetDC(IntPtr hwnd);
    [DllImport("user32")] static extern int ReleaseDC(IntPtr hwnd, IntPtr dc);
    [DllImport("gdi32")] static extern uint GetPixel(IntPtr dc, int x, int y);
    [DllImport("user32")] static extern IntPtr OpenInputDesktop(int flags, bool inherit, int access);
    [DllImport("user32")] static extern bool CloseDesktop(IntPtr desktop);
    [DllImport("user32")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32")] static extern bool IsWindowEnabled(IntPtr hwnd);
    [DllImport("user32")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("kernel32")] static extern long GetTickCount64();

    static bool Interactive() {
        if (GetSystemMetrics(0x2000) != 0 || GetForegroundWindow() == IntPtr.Zero) return false;
        var desk = OpenInputDesktop(0, false, 0x100);
        if (desk == IntPtr.Zero) return false;
        CloseDesktop(desk);
        return true;
    }
    static bool Owned(IntPtr hwnd, int pid) {
        int owner;
        return hwnd != IntPtr.Zero && GetWindowThreadProcessId(hwnd, out owner) != 0 && owner == pid;
    }
    static IntPtr Find(int pid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows(delegate(IntPtr h, IntPtr ignored) {
            if (!Owned(h,pid) || GetProp(h,"DC.Beat")==IntPtr.Zero) return true;
            found=h;
            return false;
        }, IntPtr.Zero);
        return found;
    }

    enum ProbeState { Pending, Live, Stale }

    // Require a verified alternating highlight before treating a static color as failure.
    sealed class Pixel {
        public long position, frame;
        public int previous, transitions, still;
        public bool calibrated;
        public ProbeState Sample(long pos, long seq, int level) {
            bool alternated = false;
            if (position != pos || frame == 0 || ((frame ^ seq) & 1) == 0) {
                if (position != pos) calibrated=false;
                still=transitions=0;
            } else if ((level-previous)*((seq&1)==1 ? 1 : -1) > 24) {
                if (++transitions >= 2) calibrated=true;
                still=0;
                alternated=true;
            } else {
                transitions=0;
                still = Math.Abs(level-previous) < 10 ? still+1 : 0;
            }
            position=pos; frame=seq; previous=level;
            if (calibrated && still>=5) return ProbeState.Stale;
            if (calibrated && alternated) return ProbeState.Live;
            return ProbeState.Pending;
        }
    }
    sealed class Display {
        readonly Pixel[] pods = new Pixel[8];
        long seen, sampled;
        bool reported, stale;
        public void Pause() {
            foreach (var pod in pods) if (pod!=null) pod.frame=0;
            seen=sampled=0;
        }
        public void Check(IntPtr h) {
            long seq = GetProp(h,"DC.Frame").ToInt64();
            // Allow one poll for the compositor to present the new frame.
            if (seq != seen) { seen=seq; return; }
            if (seq==0 || seq==sampled) return;
            sampled=seq;
            int bad=0, good=0;
            var dc=GetDC(IntPtr.Zero);
            if (dc==IntPtr.Zero) return;
            try {
                for (int i=0; i<pods.Length; i++) {
                    long pos=GetProp(h,"DC.Pod"+i).ToInt64();
                    var pt=new Point { X=(int)(pos & 65535), Y=(int)(pos >> 16) };
                    if (pos==0 || !ClientToScreen(h, ref pt) || GetAncestor(WindowFromPoint(pt),2)!=h) {
                        // Preserve calibration at the same location across occlusion, but
                        // require a new sequence of failures after the pod reappears.
                        if (pods[i]!=null) pods[i].frame=0;
                        continue;
                    }
                    uint rgb=GetPixel(dc,pt.X,pt.Y);
                    if (rgb==0xffffffff || GetProp(h,"DC.Frame").ToInt64()!=seq) continue;
                    if (pods[i]==null) pods[i]=new Pixel();
                    int level=(int)((rgb&255)+((rgb>>8)&255)+((rgb>>16)&255))/3;
                    ProbeState st = pods[i].Sample(pos,seq,level);
                    if (!reported && pods[i].calibrated) { reported=true; Log("display probe calibrated"); }
                    if (st == ProbeState.Stale) bad++;
                    else if (st == ProbeState.Live) {
                        good++;
                        // Early exit ONLY once a calibrated pod actually observed alternating
                        // brightness on this poll (never on baseline/stalling Pending frames).
                        if (reported) break;
                    }
                }
            } finally { ReleaseDC(IntPtr.Zero,dc); }
            bool failed=bad>0 && good==0;
            if (failed) SetProp(h,"DC.Stale",new IntPtr(GetTickCount64()));
            else RemoveProp(h,"DC.Stale");
            if (failed!=stale) Log(failed ? "display stalled despite pulse" : "display alert cleared");
            stale=failed;
        }
    }
    static void Observe(Process p, string token) {
        IntPtr h=IntPtr.Zero, beat=IntPtr.Zero;
        long prior=Clock.ElapsedMilliseconds, since=prior, lastUiProbe=prior;
        var display=new Display();
        while (!p.WaitForExit(1000)) {
            try {
                long now=Clock.ElapsedMilliseconds;
                bool gap=now-prior>5000;
                prior=now;
                if (!Owned(h,p.Id)) {
                    h=Find(p.Id); since=now; lastUiProbe=now; display=new Display();
                    if (h==IntPtr.Zero) continue;
                    Log("native probe attached pid="+p.Id);
                }
                var next=GetProp(h,"DC.Beat");
                if (gap || next==IntPtr.Zero || !Interactive() || !IsWindowEnabled(h) || GetProp(h,"DC.Busy")!=IntPtr.Zero) {
                    since=now; lastUiProbe=now; display.Pause(); continue;
                }
                bool uiResponded = true;
                if (now - lastUiProbe >= 10000) {
                    lastUiProbe = now;
                    IntPtr probeReply;
                    uiResponded = SendMessageTimeoutW(h, 0, IntPtr.Zero, IntPtr.Zero, 3, 600, out probeReply) != IntPtr.Zero;
                }
                if (beat!=next && uiResponded) { beat=next; since=now; }
                if (now-since<12000 && uiResponded) { display.Check(h); continue; }
                IntPtr reply;
                if (SendMessageTimeoutW(h,0,IntPtr.Zero,IntPtr.Zero,3,600,out reply)!=IntPtr.Zero) {
                    since=now; continue;
                }
                if (now-since>=45000 && Budget() && !p.HasExited && Matches(p) && Token()==token
                    && Owned(h,p.Id) && GetProp(h,"DC.Busy")==IntPtr.Zero
                    && Interactive() && IsWindowEnabled(h)) {
                    Log("frozen: no native heartbeat or window response for 45s pid="+p.Id);
                    p.Kill();
                    p.WaitForExit();
                    return;
                }
            } catch (Exception e) {
                since=Clock.ElapsedMilliseconds;
                Log("probe skipped: "+e.Message);
            }
        }
    }

    static void Watch(string token, int pid, ref string observed) {
        observed = token;
        using (var p = Process.GetProcessById(pid)) {
            if (!Matches(p)) return;
            var handle = p.Handle;
            Log("watch " + token);
            // Only advertise recovery when this exact session can be restarted.
            while (!Budget() && !p.WaitForExit(5000)) {}
            if (!p.HasExited) {
                using (var ready = new EventWaitHandle(true, EventResetMode.ManualReset,
                        @"Local\DeskCapsule.Ready." + token)) {
                    Log("recovery ready pid=" + pid);
                    Observe(p,token);
                }
            }
            Log("exit pid=" + pid + " code=" + p.ExitCode);
        }
        // Allow the native icon guard to finish. A clean exit removes the marker.
        Thread.Sleep(1800);
        if (Token() != token || GetSystemMetrics(0x2000) != 0) {
            Log("skip: clean exit, shutdown or replacement");
            return;
        }
        if (!Budget()) {
            Log("limit: 3 restarts in 5 minutes, awaiting manual launch");
            return;
        }
        // The app also enforces its own single-instance mutex during startup.
        Attempts.Enqueue(Clock.ElapsedMilliseconds);
        using (var child = Process.Start(new ProcessStartInfo(Exe) {
            WorkingDirectory = Path.GetDirectoryName(Exe), UseShellExecute = false
        })) Log("restart pid=" + child.Id);
    }

    static void Main() {
        try { SetThreadDpiAwarenessContext(new IntPtr(-4)); } catch (EntryPointNotFoundException) {}
        bool owner;
        using (var mutex = new Mutex(true, @"Local\DeskCapsule.Watchdog." + Exe.ToUpperInvariant().GetHashCode(), out owner)) {
            if (!owner) return;
            string observed = null;
            for (;;) {
                try {
                    var token = Token();
                    int pid;
                    if (token != null && token != observed && Int32.TryParse(token.Split('-')[0], out pid) && pid > 0) {
                        Watch(token, pid, ref observed);
                    }
                } catch (ArgumentException) { Thread.Sleep(1500); }
                  catch (Exception e) { Log("error: " + e.Message); }
                Thread.Sleep(500);
            }
        }
    }
}




"""Windows integration test. Only the temporary dummy app is ever terminated."""
import ctypes
import os
import subprocess as sp
import tempfile
import time
from pathlib import Path

def wait(check):
    for _ in range(100):
        if check():
            return
        time.sleep(.1)
    raise AssertionError(log.read_text() if log.exists() else "no log")

with tempfile.TemporaryDirectory() as tmp:
    base = Path(tmp)
    data = base / "com.deskcapsule.desktop"
    data.mkdir()
    marker = data / "session.lock"
    log = data / "watchdog.log"
    dummy = base / "Dummy.cs"
    dummy.write_text(r"""
using System;
using System.Diagnostics;
using System.IO;
class Dummy {
    static void Main() {
        var root = Path.Combine(Environment.GetEnvironmentVariable("APPDATA"), "com.deskcapsule.desktop");
        var marker = Path.Combine(root, "session.lock");
        var pid = Process.GetCurrentProcess().Id;
        File.WriteAllText(marker, "native_visible=true\nsession=" + pid + "-" + DateTime.UtcNow.Ticks);
        File.AppendAllText(Path.Combine(root, "boots"), pid + "\n");
        for (int i=0; i<600; i++) {
            var cmd = Path.Combine(root, "exit");
            if (File.Exists(cmd)) {
                var clean = File.ReadAllText(cmd) == "clean";
                File.Delete(cmd);
                if (clean) File.Delete(marker);
                Environment.Exit(clean ? 0 : 23);
            }
            System.Threading.Thread.Sleep(100);
        }
    }
}
""")
    app = base / "DeskCapsule.exe"
    guard = base / "Watchdog.exe"
    for src, dest in [(dummy, app), (Path(__file__).with_name("Watchdog.cs"), guard)]:
        sp.check_call([Path(os.environ["windir"]) / "Microsoft.NET/Framework64/v4.0.30319/csc.exe",
                       "/nologo", "/target:winexe", "/out:" + str(dest), src])
    env = dict(os.environ, APPDATA=tmp)
    marker.write_text("native_visible=true\nsession=2147483647-123")
    watcher = sp.Popen([guard], env=env)
    def watched(n):
        wait(lambda: log.exists() and log.read_text().count(" watch ") == n)
    def recovery_ready():
        token = marker.read_text().split("session=")[1].strip()
        k = ctypes.windll.kernel32
        k.OpenEventW.restype = ctypes.c_void_p
        handle = k.OpenEventW(0x100000, 0, "Local\\DeskCapsule.Ready." + token)
        if handle:
            k.CloseHandle(ctypes.c_void_p(handle))
        return bool(handle)
    def stop(mode):
        (data / "exit").write_text(mode)
    try:
        time.sleep(2.5)
        assert not (data / "boots").exists()
        print("stale marker OK")
        first = sp.Popen([app], env=env)
        watched(1)
        stop("clean")
        assert first.wait(3) == 0
        wait(lambda: "skip:" in log.read_text())
        assert len((data / "boots").read_text().splitlines()) == 1
        print("clean exit OK")
        second = sp.Popen([app], env=env)
        watched(2)
        wait(recovery_ready)
        second.kill()
        second.wait(3)
        watched(3)
        print("forced kill recovery OK")
        for n in (4, 5):
            stop("crash")
            watched(n)
            if n == 4:
                wait(recovery_ready)
            else:
                time.sleep(.3)
                assert not recovery_ready()
        stop("crash")
        wait(lambda: "limit:" in log.read_text())
        time.sleep(2)
        assert len((data / "boots").read_text().splitlines()) == 5
        print("three restarts then circuit breaker OK")
        print(log.read_text())
    finally:
        watcher.kill()
        watcher.wait()
        stop("clean")
        time.sleep(.5)

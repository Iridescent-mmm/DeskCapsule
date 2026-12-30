"""Local fault injection. Only suspends the WinForms dummy launched by this test."""
import ctypes
import os
from pathlib import Path
import subprocess as sp
import tempfile
import time

def wait_for(check, seconds=15):
    until=time.monotonic()+seconds
    while time.monotonic()<until:
        if check(): return
        time.sleep(.15)
    raise AssertionError(log.read_text() if log.exists() else 'guard not running')

with tempfile.TemporaryDirectory() as tmp:
    home=Path(tmp)
    root=home/'com.deskcapsule.desktop'
    root.mkdir()
    log=root/'watchdog.log'
    env=dict(os.environ,APPDATA=tmp)
    source=home/'dummy.cs'
    source.write_text(r"""
using System;
using System.IO;
using System.Drawing;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Windows.Forms;
class Probe : Form {
    [DllImport("user32")] static extern bool SetPropW(IntPtr h,string k,IntPtr v);
    [DllImport("user32")] static extern IntPtr GetPropW(IntPtr h,string k);
    [DllImport("user32")] static extern bool SetProcessDPIAware();
    string dir=Path.Combine(Environment.GetEnvironmentVariable("APPDATA"),"com.deskcapsule.desktop");
    int seq;
    protected override bool ShowWithoutActivation {get {return true;}}
    [STAThread] static void Main() {SetProcessDPIAware(); Application.Run(new Probe());}
    public Probe() {
        FormBorderStyle=FormBorderStyle.None; ShowInTaskbar=false; TopMost=true;
        StartPosition=FormStartPosition.Manual; Bounds=new Rectangle(12,12,12,12);
        int pid=Process.GetCurrentProcess().Id;
        File.WriteAllText(Path.Combine(dir,"session.lock"),"native_visible=true\nsession="+pid+"-"+DateTime.UtcNow.Ticks);
        File.AppendAllText(Path.Combine(dir,"boots"),pid+"\n");
        var timer=new Timer {Interval=2000};
        timer.Tick+=delegate {
            if(File.Exists(Path.Combine(dir,"stop")) || seq>80) {Close();return;}
            ++seq;
            SetPropW(Handle,"DC.Beat",(IntPtr)seq);
            SetPropW(Handle,"DC.Frame",(IntPtr)seq);
            SetPropW(Handle,"DC.Pod0",(IntPtr)(6*65536+6));
            var still=Path.Combine(dir,"still");
            if(GetPropW(Handle,"DC.Stale")!=IntPtr.Zero && File.Exists(still)) {
                File.Delete(still);
                File.WriteAllText(Path.Combine(dir,"repair"),seq.ToString());
            }
            if(!File.Exists(still)) BackColor=(seq%2==0 ? Color.FromArgb(160,160,160):Color.FromArgb(224,224,224));
        };
        timer.Start();
    }
}
""".replace('DllImport("user32")','DllImport("user32",CharSet=CharSet.Unicode,ExactSpelling=true)'))
    app=home/'DeskCapsule.exe'
    guard=home/'Watchdog.exe'
    for src,dest in [(source,app),(Path(__file__).with_name("Watchdog.cs"),guard)]:
        sp.check_call([Path(os.environ["windir"])/"Microsoft.NET/Framework64/v4.0.30319/csc.exe",
                       "/nologo","/target:winexe","/out:"+str(dest),src])
    proc=sp.Popen([app],env=env)
    watcher=sp.Popen([guard],env=env)
    try:
        wait_for(lambda: log.exists() and 'calibrated' in log.read_text(),25)
        print('live pixel calibration passed')
        start=time.monotonic()
        (root/'still').touch()
        wait_for(lambda: (root/'repair').exists(),30)
        wait_for(lambda: 'alert cleared' in log.read_text())
        assert proc.poll() is None
        print('display stall and repair signal %.1fs'%(time.monotonic()-start))
        start=time.monotonic()
        # Use the exact process handle returned by Popen, never a name or a supplied PID.
        assert ctypes.windll.ntdll.NtSuspendProcess(ctypes.c_void_p(int(proc._handle)))==0
        wait_for(lambda: len((root/'boots').read_text().splitlines())==2,70)
        assert proc.poll() is not None and 'frozen:' in log.read_text()
        print('all threads frozen to new process %.1fs'%(time.monotonic()-start))
        wait_for(lambda: log.read_text().count('calibrated')==2,25)
        print('replacement is rendering',log.read_text())
    finally:
        watcher.kill()
        watcher.wait()
        if proc.poll() is None:
            proc.kill()
            proc.wait()
        (root/'stop').touch()
        time.sleep(2.5)

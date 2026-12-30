"""Exercise only the watchdog branch of a built Windows EXE, with isolated AppData."""
from pathlib import Path
import os
import subprocess
import sys
import tempfile
import time


def exercise(exe, appdata, run):
    marker = appdata / "com.deskcapsule.desktop" / "session.lock"
    marker.parent.mkdir(exist_ok=True)
    session = f"guard-test-{run}"
    # A non-visible prior state prevents a real desktop operation even on failure.
    expected = f"native_visible=false\nsession={session}\n"
    marker.write_text(expected, encoding="ascii")
    with subprocess.Popen([sys.executable, "-c", "import time; time.sleep(15)"]) as parent:
        child = None
        try:
            child = subprocess.Popen(
                [str(exe), "--icon-guard", str(parent.pid), session],
                env=dict(os.environ, APPDATA=str(appdata)),
                creationflags=subprocess.CREATE_NO_WINDOW,
            )
            time.sleep(.4)
            assert child.poll() is None, "guard quit before its parent"
            if run % 2:
                expected = expected.replace(session, session + "-next")
                marker.write_text(expected, encoding="ascii")
            parent.kill()
            parent.wait(timeout=3)
            assert child.wait(timeout=5) == 0
            assert marker.read_text(encoding="ascii") == expected
            assert list(marker.parent.iterdir()) == [marker]
        finally:
            for proc in (child, parent):
                if proc and proc.poll() is None:
                    proc.kill()
                    proc.wait(timeout=5)


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory() as temp:
        for i in range(10):
            exercise(binary, Path(temp), i)
    print("10 guard lifecycles completed, no desktop visibility change requested")

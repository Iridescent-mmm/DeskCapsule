"""Windows integration test for the rendered NSIS install transaction.
Run after tauri build. No real account, registry, app, or desktop lifecycle calls.
"""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
nsis = root / "src-tauri/nsis"
release = root / "src-tauri/target/release"
rendered = (release / "nsis/x64/installer.nsi").read_text(encoding="utf-8-sig")
transaction = rendered.split("Section Install\n", 1)[1].split("; Save $INSTDIR", 1)[0]
assert "PageLeaveReinstall" not in rendered
assert "RMDir /r" not in rendered and "RmDir /r" not in rendered
assert "CheckIfAppIsRunning" not in transaction
assert "NSIS_HOOK_PREINSTALL" in transaction
assert "Exec" not in transaction and "RegStr" not in transaction
hooks = (nsis / "hooks.nsh").read_text().split("!macro NSIS_HOOK_POSTINSTALL")[0]
assert "upgrade.ps1" in hooks
script = (nsis / "upgrade.ps1").read_text()
# Redirect all side effects in the temporary copy. Keep real lock, log and exit codes.
script = script.replace("Get-Process -Name DeskCapsule", "Get-Process -Name DCAbsentTestProcess")
script = script.replace("DeskCapsule_SingleInstance_v1", "DCIsolatedTest_" + os.urandom(12).hex())
script = script.replace("DeskCapsule_GracefulExit", "DCAbsentTestEvent")
script = script.replace("DeskCapsule-Watchdog-", "DCAbsentTestTask-")
script = script.replace("Stop-ScheduledTask -TaskName $task", "Write-Verbose $task")
script = script.replace("$env:APPDATA", "(Split-Path $env:DC_INSTDIR -Parent)")
script = script.replace("$env:LOCALAPPDATA", "(Split-Path $env:DC_INSTDIR -Parent)")
assert "Get-Process -Name DeskCapsule" not in script and "Stop-ScheduledTask -TaskName" not in script
assert "$env:APPDATA" not in script and "$env:LOCALAPPDATA" not in script
compiler = Path(os.environ["LOCALAPPDATA"]) / "tauri/NSIS/makensis.exe"

def digest(path):
    return hashlib.sha256(path.read_bytes()).digest()

with tempfile.TemporaryDirectory(prefix="dc nsis ") as tmp:
    base = Path(tmp)
    dest = base / "installed"
    dest.mkdir()
    data = base / "com.deskcapsule.desktop"
    vault = data / "vault"
    vault.mkdir(parents=True)
    item = vault / "文件 [1].lnk"
    item.write_bytes(b"preserve this")
    layout = data / "deskcapsule_layout.json"
    layout.write_text(json.dumps({"folders": [{"apps": [{"vaulted": True, "path": str(item)}]}]}))
    before = digest(layout), digest(item)
    app = dest / "DeskCapsule.exe"
    old = root / "release-dist/0.2.3/DeskCapsule.exe"
    app.write_bytes(old.read_bytes() if old.exists() else b"old")
    old_hash = digest(app)
    (dest / "uninstall.exe").write_bytes(b"never execute the previous uninstaller")
    (base / "hooks.nsh").write_text(hooks, encoding="utf-8-sig")
    # Staged for the postinstall hook only. No scheduled tasks in this test.
    (base / "register-watchdog.ps1").write_text("exit 1")
    (base / "upgrade.ps1").write_text(script, encoding="utf-8-sig")
    (base / "test.nsi").write_text(r'''
Unicode true
RequestExecutionLevel user
SilentInstall silent
!include LogicLib.nsh
!include hooks.nsh
OutFile "test.exe"
InstallDir "$EXEDIR\installed"
!define MAINBINARYSRCPATH "''' + str(release / "deskcapsule.exe") + '''"
Section Install
''' + transaction + '''
SectionEnd
Section Uninstall
SectionEnd
''', encoding="utf-8-sig")
    subprocess.run([compiler, "/V2", "test.nsi"], cwd=base, check=True)
    def run():
        result = subprocess.run([base / "test.exe", "/S"], cwd=base, timeout=45)
        assert before == (digest(layout), digest(item))
        log = base / "DeskCapsuleBackups/upgrade.log"
        assert log.exists()
        if result.returncode:
            assert "pending-moves" in log.read_text(errors="replace").splitlines()[-1], log.read_bytes()
        return result.returncode
    pending = data / "pending-moves"
    pending.mkdir()
    receipt = pending / "blocked.json"
    receipt.write_text("{}")
    assert run() != 0 and digest(app) == old_hash
    receipt.unlink()
    for _ in range(2):
        assert run() == 0
        assert digest(app) == digest(release / "deskcapsule.exe")
        assert digest(dest / "DeskCapsule.Watchdog.exe") == digest(root / "src-tauri/resources/DeskCapsule.Watchdog.exe")
        assert (dest / "uninstall.exe").read_bytes()[:2] == b"MZ"
    assert any(digest(p) == old_hash for p in (base / "DeskCapsuleBackups").glob("*/program/DeskCapsule.exe"))
    print("NSIS blocked pending moves, upgraded and reinstalled. Layout and managed file unchanged.")


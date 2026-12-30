; DeskCapsule NSIS Lifecycle Hooks
; - Pre-install: stop current user's Watchdog and gracefully drain any running DeskCapsule instance.
; - Post-install: register per-user HKCU Run Watchdog autostart (works without admin!), best-effort
;   Scheduled Task, and start Watchdog cleanly using environment variables (safe for paths with quotes).
; - Pre-uninstall:
;   * In /UPDATE mode: ONLY stop Watchdog & gracefully exit DeskCapsule (never dismantle capsules!).
;   * In genuine uninstall: stop/remove Watchdog, run `--restore-and-exit`, and check its exit code.
;     If restore fails or files remain in vault, force `$DeleteAppDataCheckboxState = 0` so NSIS
;     NEVER deletes un-restored user files in `%APPDATA%\com.deskcapsule.desktop`!

!macro NSIS_HOOK_PREINSTALL
  Push $0
  System::Call 'Kernel32::SetEnvironmentVariable(t "DC_INSTDIR", t "$INSTDIR")'
  nsExec::ExecToLog `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -Command "try { $$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value; $$task = 'DeskCapsule-Watchdog-' + $$sid; Get-ScheduledTask -TaskName $$task -ErrorAction SilentlyContinue | Stop-ScheduledTask -ErrorAction SilentlyContinue } catch {}; try { $$sess = [Diagnostics.Process]::GetCurrentProcess().SessionId; Get-Process -Name 'DeskCapsule.Watchdog' -ErrorAction SilentlyContinue | Where-Object { $$_.SessionId -eq $$sess } | Stop-Process -Force -ErrorAction SilentlyContinue } catch {}"`
  Pop $0
  IfFileExists "$INSTDIR\${MAINBINARYNAME}.exe" 0 dc_skip_preinstall
    nsExec::ExecToLog `"$INSTDIR\${MAINBINARYNAME}.exe" --graceful-exit`
    Pop $0
  dc_skip_preinstall:
  Pop $0
!macroend

!macro NSIS_HOOK_POSTINSTALL
  Push $0
  IfFileExists "$INSTDIR\DeskCapsule.Watchdog.exe" 0 dc_skip_postinstall
    ; Always register per-user HKCU Run entry so Watchdog survives reboot even on non-elevated currentUser installs
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "DeskCapsuleWatchdog" '$\"$INSTDIR\DeskCapsule.Watchdog.exe$\"'
    System::Call 'Kernel32::SetEnvironmentVariable(t "DC_INSTDIR", t "$INSTDIR")'
    nsExec::ExecToLog `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -Command "try { $$dir = $$env:DC_INSTDIR; $$guard = Join-Path $$dir 'DeskCapsule.Watchdog.exe'; $$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value; $$user = [Security.Principal.WindowsIdentity]::GetCurrent().Name; $$name = 'DeskCapsule-Watchdog-' + $$sid; $$action = New-ScheduledTaskAction -Execute $$guard -WorkingDirectory $$dir; $$trigger = New-ScheduledTaskTrigger -AtLogOn -User $$user; $$principal = New-ScheduledTaskPrincipal -UserId $$user -LogonType Interactive -RunLevel Limited; $$settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([timespan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1); Register-ScheduledTask -TaskName $$name -Action $$action -Trigger $$trigger -Principal $$principal -Settings $$settings -Force | Out-Null; Start-ScheduledTask -TaskName $$name } catch {}"`
    Pop $0
    ; Watchdog holds a single-instance mutex; launching directly ensures it runs immediately even if Task Scheduler denied standard-user registration
    Exec '"$INSTDIR\DeskCapsule.Watchdog.exe"'
  dc_skip_postinstall:
  Pop $0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  Push $0
  System::Call 'Kernel32::SetEnvironmentVariable(t "DC_INSTDIR", t "$INSTDIR")'
  ${If} $UpdateMode = 1
    ; Upgrade path: stop Watchdog & gracefully drain DeskCapsule while preserving all capsules & vault data
    nsExec::ExecToLog `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -Command "try { $$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value; $$task = 'DeskCapsule-Watchdog-' + $$sid; Get-ScheduledTask -TaskName $$task -ErrorAction SilentlyContinue | Stop-ScheduledTask -ErrorAction SilentlyContinue } catch {}; try { $$sess = [Diagnostics.Process]::GetCurrentProcess().SessionId; Get-Process -Name 'DeskCapsule.Watchdog' -ErrorAction SilentlyContinue | Where-Object { $$_.SessionId -eq $$sess } | Stop-Process -Force -ErrorAction SilentlyContinue } catch {}"`
    Pop $0
    IfFileExists "$INSTDIR\${MAINBINARYNAME}.exe" 0 dc_skip_preuninstall_update
      nsExec::ExecToLog `"$INSTDIR\${MAINBINARYNAME}.exe" --graceful-exit`
      Pop $0
    dc_skip_preuninstall_update:
  ${Else}
    ; Genuine uninstall: remove Watchdog task + HKCU Run key, then safely return every vaulted/cloaked item to Desktop
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "DeskCapsuleWatchdog"
    nsExec::ExecToLog `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -Command "try { $$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value; $$task = 'DeskCapsule-Watchdog-' + $$sid; Get-ScheduledTask -TaskName $$task -ErrorAction SilentlyContinue | ForEach-Object { Stop-ScheduledTask -TaskName $$_.TaskName -ErrorAction SilentlyContinue; Unregister-ScheduledTask -TaskName $$_.TaskName -Confirm:$$false -ErrorAction SilentlyContinue } } catch {}; try { $$sess = [Diagnostics.Process]::GetCurrentProcess().SessionId; Get-Process -Name 'DeskCapsule.Watchdog' -ErrorAction SilentlyContinue | Where-Object { $$_.SessionId -eq $$sess } | Stop-Process -Force -ErrorAction SilentlyContinue } catch {}"`
    Pop $0
    IfFileExists "$INSTDIR\${MAINBINARYNAME}.exe" 0 dc_skip_preuninstall
      nsExec::ExecToLog `"$INSTDIR\${MAINBINARYNAME}.exe" --restore-and-exit`
      Pop $0
      ${If} $0 != 0
        ; CRITICAL: Never let NSIS RmDir /r delete %APPDATA%\com.deskcapsule.desktop when user files could not be restored!
        StrCpy $DeleteAppDataCheckboxState 0
        ${IfNot} ${Silent}
          MessageBox MB_ICONEXCLAMATION|MB_OK "部分收纳盒中的文件未能自动放回桌面（可能正被其他程序占用）。为保护您的文件安全，卸载程序已自动保留数据目录：%APPDATA%\com.deskcapsule.desktop，请在关闭占用程序后手动检查。"
        ${EndIf}
      ${EndIf}
    dc_skip_preuninstall:
  ${EndIf}
  Pop $0
!macroend

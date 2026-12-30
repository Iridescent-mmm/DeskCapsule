!define DC_SCRIPT "${__FILEDIR__}\upgrade.ps1"
!define DC_TASK_SCRIPT "${__FILEDIR__}\register-watchdog.ps1"
!macro NSIS_HOOK_PREINSTALL
  File "/oname=register-watchdog.ps1" "${DC_TASK_SCRIPT}"
  File "/oname=upgrade.ps1" "${DC_SCRIPT}"
  System::Call 'Kernel32::SetEnvironmentVariable(t "DC_INSTDIR", t "$INSTDIR")'
  nsExec::ExecToLog `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File "$PLUGINSDIR\upgrade.ps1"`
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONSTOP "安装已停止。请确认收纳操作完成，安全退出旧版并检查磁盘空间。详情见 %LOCALAPPDATA%\DeskCapsuleBackups\upgrade.log" /SD IDOK
    SetErrorLevel 2
    Abort
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  Push $0
  ; Retarget an existing portable autostart without enabling it for other users.
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "DeskCapsule"
  ${If} $0 != ""
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "DeskCapsule" '$\"$INSTDIR\${MAINBINARYNAME}.exe$\"'
  ${EndIf}
  IfFileExists "$INSTDIR\DeskCapsule.Watchdog.exe" 0 dc_skip_postinstall
    ; Prefer the logon task. Only use Run when task registration fails.
    System::Call 'Kernel32::SetEnvironmentVariable(t "DC_INSTDIR", t "$INSTDIR")'
    nsExec::ExecToLog `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File "$PLUGINSDIR\register-watchdog.ps1"`
    Pop $0
    ${If} $0 == 0
      DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "DeskCapsuleWatchdog"
      nsExec::ExecToLog `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -WindowStyle Hidden -Command "Start-ScheduledTask -TaskName ('DeskCapsule-Watchdog-' + [Security.Principal.WindowsIdentity]::GetCurrent().User.Value)"`
      Pop $0
    ${Else}
      ClearErrors
      WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "DeskCapsuleWatchdog" '$\"$INSTDIR\DeskCapsule.Watchdog.exe$\"'
      IfErrors 0 +2
        MessageBox MB_ICONEXCLAMATION "守护程序无法注册登录启动，当前会话仍会启动守护程序。" /SD IDOK
    ${EndIf}
    ; Watchdog holds a single-instance mutex; launching directly ensures it runs immediately even if Task Scheduler denied standard-user registration
    Exec '"$INSTDIR\DeskCapsule.Watchdog.exe"'
  dc_skip_postinstall:
  Pop $0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  Push $0
  System::Call 'Kernel32::SetEnvironmentVariable(t "DC_INSTDIR", t "$INSTDIR")'
  ${If} $UpdateMode = 1
    ; This installer upgrades in place. Never remove programs for /UPDATE.
    SetErrorLevel 2
    Abort
  ${Else}
    ; Genuine uninstall: remove Watchdog task + HKCU Run key, then safely return every vaulted/cloaked item to Desktop
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "DeskCapsuleWatchdog"
    nsExec::ExecToLog `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -Command "try { $$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value; $$task = 'DeskCapsule-Watchdog-' + $$sid; Get-ScheduledTask -TaskName $$task -ErrorAction SilentlyContinue | ForEach-Object { Stop-ScheduledTask -TaskName $$_.TaskName -ErrorAction SilentlyContinue; Unregister-ScheduledTask -TaskName $$_.TaskName -Confirm:$$false -ErrorAction SilentlyContinue } } catch {}; try { $$sess = [Diagnostics.Process]::GetCurrentProcess().SessionId; Get-Process -Name 'DeskCapsule.Watchdog' -ErrorAction SilentlyContinue | Where-Object { $$_.SessionId -eq $$sess } | Stop-Process -Force -ErrorAction SilentlyContinue } catch {}"`
    Pop $0
    IfFileExists "$INSTDIR\${MAINBINARYNAME}.exe" 0 dc_skip_preuninstall
      nsExec::ExecToLog `"$INSTDIR\${MAINBINARYNAME}.exe" --restore-and-exit`
      Pop $0
      ${If} $0 != 0
        MessageBox MB_ICONEXCLAMATION "放回未完成，已停止卸载并保留数据。请检查文件占用后重试。" /SD IDOK
        SetErrorLevel 2
        Abort
      ${EndIf}
    dc_skip_preuninstall:
  ${EndIf}
  Pop $0
!macroend

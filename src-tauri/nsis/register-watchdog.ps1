try { $ErrorActionPreference = 'Stop'
    $dir = $env:DC_INSTDIR
    $guard = Join-Path $dir 'DeskCapsule.Watchdog.exe'
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $user = [Security.Principal.WindowsIdentity]::GetCurrent().Name
    $name = 'DeskCapsule-Watchdog-' + $sid
    $action = New-ScheduledTaskAction -Execute $guard -WorkingDirectory $dir
    $trigger = New-ScheduledTaskTrigger -AtLogOn -User $user
    $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
    $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([timespan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)
    Register-ScheduledTask -TaskName $name -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null
    exit 0
} catch { exit 1 }

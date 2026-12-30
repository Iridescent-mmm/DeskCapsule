param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = 'Stop'
$exeFile = Get-Item -LiteralPath $Exe
if ($exeFile.Name -ne 'DeskCapsule.exe') { throw 'Expected DeskCapsule.exe' }
$dir = $exeFile.DirectoryName
$name = 'DeskCapsule-Watchdog-' + [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$user = [Security.Principal.WindowsIdentity]::GetCurrent().Name
$guard = Join-Path $dir 'DeskCapsule.Watchdog.exe'
$tmp = Join-Path $dir ("watchdog-" + [guid]::NewGuid() + ".exe")
try {
    & "$env:windir\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /platform:x64 /target:winexe /optimize+ "/out:$tmp" "$PSScriptRoot\Watchdog.cs"
    if ($LASTEXITCODE) { throw 'Watchdog build failed' }
    $existing = Get-ScheduledTask -TaskName $name -ErrorAction SilentlyContinue
    if ($existing -and $existing.State -eq 'Running') {
        Stop-ScheduledTask -TaskName $name -ErrorAction SilentlyContinue
        Start-Sleep -Seconds 1
    }
    Get-Process -Name 'DeskCapsule.Watchdog' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 300
    Move-Item -LiteralPath $tmp -Destination $guard -Force
} finally {
    if (Test-Path -LiteralPath $tmp) {
        Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
    }
}
# Always register per-user HKCU Run fallback (succeeds without admin privileges)
Set-ItemProperty -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'DeskCapsuleWatchdog' -Value "`"$guard`"" -ErrorAction SilentlyContinue
$taskOk = $false
try {
    $action = New-ScheduledTaskAction -Execute $guard -WorkingDirectory $dir
    $trigger = New-ScheduledTaskTrigger -AtLogOn -User $user
    $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
    $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([timespan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)
    Register-ScheduledTask -TaskName $name -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null
    Start-ScheduledTask -TaskName $name
    $taskOk = $true
} catch {
    Write-Warning "ScheduledTask registration skipped (non-elevated): $($_.Exception.Message); launching Watchdog via HKCU Run fallback."
    Start-Process -FilePath $guard -WorkingDirectory $dir
}
Start-Sleep -Seconds 2
if ($taskOk) {
    Get-ScheduledTask -TaskName $name | Select-Object TaskName,State
} else {
    Get-Process -Name 'DeskCapsule.Watchdog' -ErrorAction SilentlyContinue | Select-Object ProcessName,Id
}

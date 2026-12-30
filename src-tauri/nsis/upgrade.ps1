# Called by the per-user installer from its private extraction directory.
# Windows PowerShell 5.1. All file operations use literal paths.
$ErrorActionPreference = 'Stop'

function Get-UpgradeHash($path) {
    # NSIS can run 32-bit Windows PowerShell without the Get-FileHash module.
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        $stream = [IO.File]::OpenRead($path)
        try { [Convert]::ToBase64String($sha.ComputeHash($stream)) }
        finally { $stream.Dispose() }
    } finally { $sha.Dispose() }
}

function Copy-VerifiedFile($source, $destination) {
    [IO.File]::Copy($source, $destination, $false)
    if ((Get-UpgradeHash $source) -ne (Get-UpgradeHash $destination)) {
        throw "Backup verification failed: $source"
    }
}

function Save-UpgradeState($data, $backup) {
    $layout = Join-Path $data 'deskcapsule_layout.json'
    $items = @()
    if (!(Test-Path -LiteralPath $data)) { return }
    $files = @(Get-ChildItem -LiteralPath $data -Force -File -Filter 'deskcapsule_layout.json*')
    foreach ($file in $files) {
        Copy-VerifiedFile $file.FullName (Join-Path $backup $file.Name)
    }
    foreach ($name in 'pending-moves','folder-attributes') {
        $dir = Join-Path $data $name
        if (!(Test-Path -LiteralPath $dir)) { continue }
        $target = [IO.Directory]::CreateDirectory((Join-Path $backup $name))
        foreach ($file in Get-ChildItem -LiteralPath $dir -Force) {
            if ($file.PSIsContainer) { throw "Unexpected metadata directory: $name" }
            Copy-VerifiedFile $file.FullName (Join-Path $target.FullName $file.Name)
            if ($name -eq 'pending-moves') { throw 'Unresolved file operation. Review pending-moves before upgrading.' }
        }
    }
    if (!(Test-Path -LiteralPath $layout)) {
        $vault = Join-Path $data 'vault'
        if ($files.Count -or ((Test-Path -LiteralPath $vault) -and @(Get-ChildItem -LiteralPath $vault -Force).Count)) {
            throw 'Missing layout with existing data'
        }
        return
    }
    $cfg = [IO.File]::ReadAllText((Join-Path $backup 'deskcapsule_layout.json')) | ConvertFrom-Json
    if ($cfg.folders -isnot [array]) { throw 'Invalid layout' }
    foreach ($folder in $cfg.folders) {
        if ($folder.apps -isnot [array]) { throw 'Invalid capsule' }
        $items += $folder.apps
    }
    $items += @($cfg.desktopApps)
    $vault = Join-Path $data 'vault'
    if (Test-Path -LiteralPath $vault) {
        $copies = [IO.Directory]::CreateDirectory((Join-Path $backup 'vault'))
        # Do not follow links or recurse into projects. Those remain in place.
        foreach ($entry in Get-ChildItem -LiteralPath $vault -File -Force) {
            if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { continue }
            Copy-VerifiedFile $entry.FullName (Join-Path $copies.FullName $entry.Name)
        }
    }
    foreach ($item in $items) {
        if ($item.vaulted) {
            if (!$item.path -or !(Test-Path -LiteralPath $item.path)) { throw 'A managed item is missing or unavailable' }
            $item.path
        }
    }
}

function Install-VerifiedPayload($stage, $install, $data, $backupRoot, [scriptblock]$beforeReplace) {
    $names = @('DeskCapsule.Watchdog.exe','uninstall.exe','DeskCapsule.exe')
    $base = [IO.Path]::GetFullPath($install).TrimEnd('\')
    foreach ($protected in $data,$backupRoot) {
        $root = [IO.Path]::GetFullPath($protected).TrimEnd('\')
        if (($base+'\').StartsWith($root+'\', [StringComparison]::OrdinalIgnoreCase)) { throw 'Unsafe install path' }
    }
    if ($base -match '(?i)\\\.DeskCapsuleVault(\\|$)') { throw 'Cannot install inside a vault' }
    $id = [guid]::NewGuid().ToString('N')
    $backup = Join-Path $backupRoot ("upgrade-$(Get-Date -Format yyyyMMdd-HHmmss)-" + $id.Substring(0,8))
    $old = [IO.Directory]::CreateDirectory((Join-Path $backup 'program')).FullName
    $items = @(Save-UpgradeState $data $backup)
    foreach ($item in $items) {
        $managed = [IO.Path]::GetFullPath($item).TrimEnd('\')
        if (($base+'\').StartsWith($managed+'\', [StringComparison]::OrdinalIgnoreCase)) {
            throw 'Installation directory is managed by a capsule'
        }
    }
    $layout = Join-Path $backup 'deskcapsule_layout.json'
    $null = [IO.Directory]::CreateDirectory($base)
    if ((Get-Item -Force -LiteralPath $base).Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw 'Cannot install through a directory link'
    }
    $scratch = Join-Path $base ('.dc-stage-' + $id)
    $null = [IO.Directory]::CreateDirectory($scratch)
    $changed = [Collections.Generic.List[string]]::new()
    try {
        foreach ($name in $names) {
            $dst = Join-Path $base $name
            if ($items -contains $dst) { throw 'Install path overlaps a managed item' }
            if ([IO.File]::Exists($dst)) {
                Copy-VerifiedFile $dst (Join-Path $old $name)
            }
            Copy-VerifiedFile (Join-Path $stage $name) (Join-Path $scratch $name)
        }
        if ($beforeReplace) { & $beforeReplace }
        foreach ($name in $names) {
            $dst = Join-Path $base $name
            $src = Join-Path $scratch $name
            if ([IO.File]::Exists((Join-Path $old $name))) {
                [IO.File]::Replace($src,$dst,(Join-Path $scratch "$name.previous"))
            } else {
                [IO.File]::Move($src,$dst)
            }
            $changed.Add($name)
            if ((Get-UpgradeHash $dst) -ne (Get-UpgradeHash (Join-Path $stage $name))) {
                throw "Installed file verification failed: $name"
            }
        }
        if ([IO.File]::Exists($layout) -and (Get-UpgradeHash $layout) -ne (Get-UpgradeHash (Join-Path $data 'deskcapsule_layout.json'))) {
            throw 'Layout changed during update'
        }
        foreach ($path in $items) {
            if (!(Test-Path -LiteralPath $path)) { throw 'Managed item became unavailable' }
        }
        "Verified $($items.Count) managed entries. Backup: $backup"
    } catch {
        $errorRecord = $_
        $changed.Reverse()
        foreach ($name in $changed) {
            $dst = Join-Path $base $name
            $previous = Join-Path $scratch "$name.previous"
            try {
                if ([IO.File]::Exists($previous)) {
                    [IO.File]::Replace($previous,$dst,(Join-Path $scratch "$name.failed"))
                } else {
                    [IO.File]::Delete($dst)
                }
            } catch { Write-Warning "Rollback failed for $name. Backup: $old" }
        }
        throw $errorRecord
    } finally {
        foreach ($name in $names) {
            foreach ($suffix in '','.previous','.failed') {
                try { [IO.File]::Delete((Join-Path $scratch ($name+$suffix))) } catch {}
            }
        }
        try { [IO.Directory]::Delete($scratch) } catch {}
    }
}

function Invoke-DeskCapsuleUpgrade {
    $install = $env:DC_INSTDIR
    if (!$install) { throw 'No installation directory' }
    $session = (Get-Process -Id $PID).SessionId
    $running = @(Get-Process -Name DeskCapsule -ErrorAction SilentlyContinue | Where-Object SessionId -eq $session)
    if ($running.Count) {
        $event = [Threading.EventWaitHandle]::OpenExisting('Local\DeskCapsule_GracefulExit')
        try { $null = $event.Set() } finally { $event.Dispose() }
        foreach ($process in $running) {
            if (!$process.WaitForExit(25000)) { throw 'Application busy. Exit safely from the tray and retry.' }
        }
    }
    # A process can start between enumeration and backup. Reserve the same
    # single-instance name as the application until all file checks finish.
    $fresh = $false
    $gate = [Threading.Mutex]::new($false,'Local\DeskCapsule_SingleInstance_v1',[ref]$fresh)
    try {
        if (!$fresh) { throw 'DeskCapsule is still running' }
        $data = Join-Path $env:APPDATA 'com.deskcapsule.desktop'
        if ($running.Count -and (Test-Path -LiteralPath (Join-Path $data 'session.lock'))) {
            throw 'Unclean shutdown, check recovery before updating'
        }
        Install-VerifiedPayload $PSScriptRoot $install $data $backupRoot {
            $task = 'DeskCapsule-Watchdog-' + [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
            if (Get-Command Stop-ScheduledTask -ErrorAction SilentlyContinue) {
                Stop-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue
            }
            foreach ($guard in Get-Process -Name DeskCapsule.Watchdog -ErrorAction SilentlyContinue) {
                if ($guard.SessionId -eq $session) {
                    Stop-Process -InputObject $guard -Force
                    if (!$guard.WaitForExit(5000)) { throw 'Watchdog busy' }
                }
            }
        }
    } finally { $gate.Dispose() }
}

if ($MyInvocation.InvocationName -ne '.') {
    $backupRoot = Join-Path $env:LOCALAPPDATA 'DeskCapsuleBackups'
    $null = [IO.Directory]::CreateDirectory($backupRoot)
    $log = Join-Path $backupRoot 'upgrade.log'
    try {
        $result = Invoke-DeskCapsuleUpgrade
        Add-Content -LiteralPath $log -Value "$(Get-Date -Format o) $result" -ErrorAction SilentlyContinue
        exit 0
    } catch {
        Add-Content -LiteralPath $log -Value "$(Get-Date -Format o) $($_.Exception.Message)"
        exit 2
    }
}


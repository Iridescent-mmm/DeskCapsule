# Run with Windows PowerShell 5.1. No registry, desktop or real app operations.
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\..\src-tauri\nsis\upgrade.ps1"
$root = Join-Path ([IO.Path]::GetTempPath()) ('dc-upgrade-' + [guid]::NewGuid())
$stage = "$root\new"
$dest = "$root\installed"
$data = "$root\data"
$backups = "$root\backup"
$names = 'DeskCapsule.Watchdog.exe','uninstall.exe','DeskCapsule.exe'
function Assert-Value($actual,$expected) {
    if ($actual -ne $expected) { throw "Expected $expected got $actual" }
}
function Check-Upgrade($failure) {
    $failed = $false
    try { Install-VerifiedPayload $stage $dest $data $backups }
    catch { $failed=$true; if (!$failure) { throw }; Write-Host "Blocked: $($_.Exception.Message)" }
    Assert-Value $failed $failure
    Assert-Value (Get-FileHash -LiteralPath $item).Hash $original
    Assert-Value (Get-FileHash -LiteralPath $layout).Hash $snapshot
    foreach ($name in $names) {
        $prefix = if ($failure) {'old'} else {'new'}
        Assert-Value ([IO.File]::ReadAllText("$dest\$name")) "$prefix-$name"
    }
}
try {
    foreach ($path in $stage,$dest,"$data\vault","$data\pending-moves","$data\folder-attributes") {
        $null = [IO.Directory]::CreateDirectory($path)
    }
    foreach ($name in $names) {
        [IO.File]::WriteAllText("$stage\$name","new-$name")
        [IO.File]::WriteAllText("$dest\$name","old-$name")
    }
    $item = "$data\vault\a [1].lnk"
    [IO.File]::WriteAllText($item,'keep this content')
    $original = (Get-FileHash -LiteralPath $item).Hash
    $layout = "$data\deskcapsule_layout.json"
    $json = @{folders=@(@{apps=@(@{path=$item;vaulted=$true})});desktopApps=@()}|ConvertTo-Json -Depth 6
    [IO.File]::WriteAllText($layout,$json)
    [IO.File]::WriteAllText("$data\folder-attributes\one.json",'receipt')
    $snapshot = (Get-FileHash $layout).Hash
    [IO.File]::WriteAllText("$data\pending-moves\one.json",'pending')
    Check-Upgrade $true
    [IO.File]::Delete("$data\pending-moves\one.json")
    $locked=[IO.File]::Open("$dest\DeskCapsule.exe",'Open','Read','Read')
    try { Check-Upgrade $true } finally { $locked.Dispose() }
    [IO.File]::WriteAllText($layout,'{')
    $snapshot = (Get-FileHash $layout).Hash
    Check-Upgrade $true
    [IO.File]::WriteAllText($layout,$json)
    $snapshot = (Get-FileHash $layout).Hash
    [IO.File]::WriteAllText($backups+'.file','blocked')
    $backups += '.file'
    Check-Upgrade $true
    $backups = "$root\backup"
    [IO.File]::Move($item,"$item.offline")
    try {
        $refused = $false
        try { Install-VerifiedPayload $stage $dest $data $backups }
        catch { $refused = $_.Exception.Message -like '*missing or unavailable*' }
        Assert-Value $refused $true
    } finally { [IO.File]::Move("$item.offline",$item) }
    Check-Upgrade $false
    Check-Upgrade $false
    $saved = Get-ChildItem -LiteralPath $backups -Directory | Sort-Object CreationTime -Descending | Select-Object -First 1
    Assert-Value (Get-FileHash "$($saved.FullName)\deskcapsule_layout.json").Hash $snapshot
    Assert-Value (Get-FileHash -LiteralPath "$($saved.FullName)\vault\a [1].lnk").Hash $original
    Assert-Value ([IO.File]::ReadAllText("$($saved.FullName)\folder-attributes\one.json")) 'receipt'
    Write-Host 'Upgrade rollback, backup and reinstall checks passed'
} finally {
    if ((Split-Path $root -Parent) -eq [IO.Path]::GetTempPath().TrimEnd('\') -and (Split-Path $root -Leaf) -match '^dc-upgrade-[a-f0-9-]{36}$') {
        Remove-Item -LiteralPath $root -Recurse -Force
    }
}


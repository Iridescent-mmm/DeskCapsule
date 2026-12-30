param(
    [ValidateRange(1,1000)][int]$Rounds=20,
    [ValidateRange(0,10000)][int]$UiCycles=100,
    [switch]$LiveGrid,
    [string]$Binary
)
$ErrorActionPreference='Stop'
$oldPath=$env:Path
$oldCycles=$env:DC_UI_CYCLES
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    if (!(Get-Command rc.exe -ErrorAction SilentlyContinue)) {
        $sdk=Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\rc.exe' |
            Sort-Object FullName -Descending | Select-Object -First 1
        if (!$sdk) {throw 'Install the Windows SDK or set PATH to include rc.exe'}
        $env:Path="$($sdk.DirectoryName);$env:Path"
    }
    npm.cmd test
    if ($LASTEXITCODE) {throw 'Frontend tests failed'}
    npm.cmd run build
    if ($LASTEXITCODE) {throw 'Production build failed'}
    $flags=@('--offline','--locked','--manifest-path','src-tauri/Cargo.toml')
    cargo test @flags
    if ($LASTEXITCODE) {throw 'Rust tests failed'}
    $artifacts=cargo test @flags --lib --no-run --message-format=json |
        ForEach-Object { $_ | ConvertFrom-Json } |
        Where-Object { $_.executable -and $_.target.name -eq 'deskcapsule_lib' }
    $exe=($artifacts | Select-Object -Last 1).executable
    if (!$exe -or $LASTEXITCODE) {throw 'Missing test binary'}
    for ($round=1; $round -le $Rounds; $round++) {
        $result=& $exe process_killed_between_hide_and_save interrupted_hide_and_rename receipt_survives_failed_save file_operations_and_exit_exclude delayed_shell_actions real_cross_drive_round_trip --quiet
        if ($LASTEXITCODE -or !($result -match '6 passed')) {throw "Round $round failed. $result"}
    }
    Write-Output "$Rounds rounds of six recovery and concurrency checks passed"
    if ($LiveGrid) {
        & $exe live_grid_scan_stability --ignored --nocapture
        if ($LASTEXITCODE) {throw 'Explorer scan failed'}
    }
    if ($Binary) {
        python tests/icon_guard_smoke.py $Binary
        if ($LASTEXITCODE) {throw 'Icon guard check failed'}
    }
    $env:DC_UI_CYCLES="$UiCycles"
    python -u tests/desktop_smoke.py
    if ($LASTEXITCODE) {throw 'Edge interaction checks failed'}
} finally {
    $env:Path=$oldPath
    $env:DC_UI_CYCLES=$oldCycles
    Pop-Location
}

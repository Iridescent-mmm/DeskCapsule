param(
    [Parameter(Mandatory)][int]$RootId,
    [Parameter(Mandatory)][string]$Csv,
    [ValidateRange(5,3600)][int]$Interval = 60,
    [ValidateRange(1,168)][int]$Hours = 24
)
# Read-only sampler for one DeskCapsule session. Do not follow PID reuse.
$ErrorActionPreference = 'Stop'
$root = Get-Process -Id $RootId
if ($root.ProcessName -ne 'DeskCapsule' -or (Test-Path -LiteralPath $Csv)) {
    throw 'Expected a DeskCapsule PID and a new CSV path'
}
$null = $root.Handle # Retain access to the exit code after the process exits.
$started = $root.StartTime
$deadline = (Get-Date).AddHours($Hours)
do {
    $now = Get-Date
    $status = 'ok'
    $members = @()
    try {
        if ($root.HasExited) {
            $status = "exit=$($root.ExitCode)"
        } else {
            $members = @($root)
            $root.Refresh()
            $tree = Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe' OR Name='DeskCapsule.exe'" -Property ProcessId,ParentProcessId,CreationDate -OperationTimeoutSec 10
            for ($i = 0; $i -lt $members.Count; $i++) {
                foreach ($child in $tree) {
                    if ($child.ParentProcessId -ne $members[$i].Id -or $child.CreationDate -lt $started.AddSeconds(-1) -or $child.ProcessId -in $members.Id) { continue }
                    $p = Get-Process -Id $child.ProcessId -ErrorAction SilentlyContinue
                    if ($p -and $p.ProcessName -in 'DeskCapsule','msedgewebview2') { $members += $p }
                }
            }
        }
        $row = [ordered]@{ time=$now.ToString('o'); pid=$RootId; processes=$members.Count }
        foreach ($property in 'CPU','Handles','PrivateMemorySize64','WorkingSet64') {
            $row[$property] = ($members | Measure-Object $property -Sum).Sum
            $row["main_$property"] = $root.$property
        }
    } catch {
        $row = [ordered]@{ time=$now.ToString('o'); pid=$RootId; processes=0; CPU=$null; main_CPU=$null; Handles=$null; main_Handles=$null; PrivateMemorySize64=$null; main_PrivateMemorySize64=$null; WorkingSet64=$null; main_WorkingSet64=$null }
        if ($root.HasExited) { $status = 'exited' } else { $status = $_.Exception.GetType().Name }
    }
    $row['status'] = $status
    [pscustomobject]$row | Export-Csv -LiteralPath $Csv -NoTypeInformation -Append -Encoding UTF8
    if ($root.HasExited -or $now -ge $deadline) { break }
    Start-Sleep -Seconds $Interval
} while ($true)

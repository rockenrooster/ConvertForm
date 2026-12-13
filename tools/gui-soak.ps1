<#
Stability soak through the window, on a development instance with its own data folder: one folder of mixed files
(tools\bench\corpus.py soak <folder>: about 3000 pictures, songs and clips) is added, spreads over the three tabs, and
each tab is converted, round after round. Each tab's line reports its time, the outputs and leftover temporary files
on disk, the peak and settled memory, and the slowest answer of the window to UI Automation while it worked.

  powershell -ExecutionPolicy Bypass -File tools\gui-soak.ps1 -In <folder> -Out <empty folder> [-Rounds 2]

Exit code: the number of failed checks (a tab whose outputs or temporary files do not add up, a timeout).
#>
param(
    [string]$Exe,
    [Parameter(Mandatory)][string]$In,
    [Parameter(Mandatory)][string]$Out,
    [int]$Rounds = 2
)
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$Tree = [System.Windows.Automation.TreeScope]
function All($w) { $w.FindAll($Tree::Descendants, [System.Windows.Automation.Condition]::TrueCondition) }
function Named($w, $pattern, $type = "") {
    foreach ($e in (All $w)) { if ($e.Current.Name -match $pattern -and ($type -eq "" -or $e.Current.ControlType.ProgrammaticName -eq "ControlType.$type")) { return $e } }
    return $null
}
function Invoke-Element($e) {
    $p = $null
    if ($e -and $e.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$p)) { $p.Invoke(); return $true }
    return $false
}

# (Set here: Windows PowerShell started with -File leaves $PSScriptRoot empty in parameter defaults.)
if (-not $Exe) { $Exe = Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) "..\target\release\ConvertForm.exe" }
$Exe = (Resolve-Path $Exe).Path
$In = (Resolve-Path $In).Path
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$env:CONVERTFORM_DEV = "soak"
$data = Join-Path $env:LOCALAPPDATA "ConvertForm-dev-soak"
Remove-Item $data, (Join-Path $env:APPDATA "ConvertForm-dev-soak") -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $data | Out-Null
$settings = [ordered]@{
    imported = $true
    check_updates = $false
    images = @{ destination = @{ folder = (Join-Path $Out "images"); existing = "Replace" } }
    audio = @{ destination = @{ folder = (Join-Path $Out "audio"); existing = "Replace" } }
    video = @{ destination = @{ folder = (Join-Path $Out "video"); existing = "Replace" } }
}
$settings | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8 (Join-Path $data "settings.json")

$process = Start-Process $Exe -ArgumentList ('"' + $In + '"') -PassThru
$root = [System.Windows.Automation.AutomationElement]::RootElement
$title = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty, "ConvertForm (dev: soak)")
$window = $null
for ($i = 0; $i -lt 100 -and -not $window; $i++) { Start-Sleep -Milliseconds 200; $window = $root.FindFirst($Tree::Children, $title) }
if (-not $window) { Write-Host "FAIL the window did not open"; exit 1 }
Start-Sleep -Seconds 3

$failures = 0
foreach ($round in 1..$Rounds) {
    foreach ($tab in @(@{ Name = "Images"; Noun = "image" }, @{ Name = "Audio"; Noun = "audio file" }, @{ Name = "Video"; Noun = "video" })) {
        $tabButton = Named $window "^$($tab.Name)(\s+\d+)?$" "Button"
        # A tab the folder gave no files is left out.
        if (-not $tabButton -or $tabButton.Current.Name -notmatch "\d") { continue }
        [void](Invoke-Element $tabButton)
        Start-Sleep -Milliseconds 500
        $convert = Named $window "^Convert (\d+) $($tab.Noun)" "Button"
        if (-not $convert) { Write-Host "FAIL round $round $($tab.Name): no Convert button"; $failures++; continue }
        $count = [int]([regex]::Match($convert.Current.Name, '\d+').Value)
        $clock = [Diagnostics.Stopwatch]::StartNew()
        [void](Invoke-Element $convert)
        [long]$peak = 0
        $slowest = 0
        Start-Sleep -Seconds 1
        while ($true) {
            $query = [Diagnostics.Stopwatch]::StartNew()
            $stop = Named $window "^Stop$" "Button"
            $slowest = [Math]::Max($slowest, $query.ElapsedMilliseconds)
            $process.Refresh()
            $peak = [Math]::Max($peak, $process.PrivateMemorySize64)
            if (-not $stop) { break }
            if ($clock.Elapsed.TotalMinutes -gt 30) { Write-Host "FAIL round $round $($tab.Name): still running after 30 minutes"; $failures++; break }
            Start-Sleep -Milliseconds 700
        }
        $folder = Join-Path $Out $tab.Name.ToLower()
        $made = @(Get-ChildItem $folder -Recurse -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -notlike "*.cftmp*" }).Count
        $temporary = @(Get-ChildItem $folder -Recurse -File -Filter "*.cftmp*" -ErrorAction SilentlyContinue).Count
        $process.Refresh()
        Write-Host ("round {0} {1}: {2} files in {3:N1} s, {4} outputs, {5} temporary left, peak private {6:N0} MB, settled {7:N0} MB, slowest answer {8} ms" -f `
            $round, $tab.Name, $count, $clock.Elapsed.TotalSeconds, $made, $temporary, ($peak / 1MB), ($process.PrivateMemorySize64 / 1MB), $slowest)
        if ($made -ne $count -or $temporary -ne 0) { $failures++ }
    }
}
$process.Refresh()
Write-Host ("end: private {0:N0} MB, working set {1:N0} MB, {2} handles, {3} threads" -f ($process.PrivateMemorySize64 / 1MB), ($process.WorkingSet64 / 1MB), $process.HandleCount, $process.Threads.Count)
[void]$process.CloseMainWindow()
if (-not $process.WaitForExit(15000)) { Write-Host "FAIL the window did not close"; $failures++; Stop-Process -Id $process.Id -Force }
Write-Host "failures: $failures"
exit $failures

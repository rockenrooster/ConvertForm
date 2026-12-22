<#
Drives ConvertForm's window through Windows UI Automation (egui publishes its widgets through AccessKit), on a
development instance with its own data folder, so an installed copy and its settings are never touched.

It adds files from the command line and from a second start (as Send to does while the window is open), converts on
each tab and checks the outputs, stops a video batch and checks that nothing half-written is left, walks the FLAC
level switch in Settings with its warning, walks a pretend update's bar (What's new, Install now, Later), opens About,
and closes the window.

  powershell -ExecutionPolicy Bypass -Command "& tools\gui-smoke.ps1 -Out <empty folder> -Images a.jpg,b.png
      -Audio c.flac,d.m4a -Video e.mkv,f.webm -LongVideo g.mp4 [-Exe target\release\ConvertForm.exe]"

Exit code 0 when every check passes.
#>
param(
    [string]$Exe = (Join-Path $PSScriptRoot "..\target\release\ConvertForm.exe"),
    [Parameter(Mandatory)][string[]]$Images,
    [Parameter(Mandatory)][string[]]$Audio,
    [Parameter(Mandatory)][string[]]$Video,
    # A video long enough to stop part-way (a minute of 1080p, say).
    [Parameter(Mandatory)][string]$LongVideo,
    [Parameter(Mandatory)][string]$Out,
    [string]$Dev = "smoke"
)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
# The window's symbols, by code so this file stays ASCII (Windows PowerShell reads BOM-less files as ANSI).
$Tick = [string][char]0x2713
$Gear = [string][char]0x2699
$Info = [string][char]0x24D8
$Tree = [System.Windows.Automation.TreeScope]
$script:failures = @()

function Check([bool]$ok, [string]$what) {
    if ($ok) { Write-Host "ok   $what" } else { Write-Host "FAIL $what"; $script:failures += $what }
}

function Get-Elements($root) {
    $root.FindAll($Tree::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
}

# The first element whose name matches, waiting up to $Seconds for it to appear.
function Find-Named($root, [string]$Pattern, [double]$Seconds = 10, [string]$Type = "") {
    $deadline = (Get-Date).AddSeconds($Seconds)
    do {
        foreach ($e in (Get-Elements $root)) {
            if ($e.Current.Name -match $Pattern -and ($Type -eq "" -or $e.Current.ControlType.ProgrammaticName -eq "ControlType.$Type")) { return $e }
        }
        Start-Sleep -Milliseconds 200
    } while ((Get-Date) -lt $deadline)
    return $null
}

# Whether the saved settings come to fulfil the condition (they are written a moment after a change).
function Wait-Saved([scriptblock]$Condition) {
    $deadline = (Get-Date).AddSeconds(10)
    do {
        Start-Sleep -Milliseconds 300
        try { $saved = Get-Content (Join-Path $data "settings.json") -Raw | ConvertFrom-Json } catch { continue }
        if (& $Condition $saved) { return $true }
    } while ((Get-Date) -lt $deadline)
    return $false
}

function Count-Named($root, [string]$Pattern) {
    @(Get-Elements $root | Where-Object { $_.Current.Name -match $Pattern }).Count
}

function Click($element, [string]$What) {
    if ($null -eq $element) { Check $false "found $What"; return $false }
    $pattern = $null
    if ($element.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) { $pattern.Invoke(); return $true }
    if ($element.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$pattern)) { $pattern.Toggle(); return $true }
    if ($element.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$pattern)) { $pattern.Expand(); return $true }
    Check $false "clickable $What ($($element.Current.ControlType.ProgrammaticName))"
    return $false
}

function Toggle-State($element) {
    $pattern = $null
    if ($element -and $element.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$pattern)) { return $pattern.Current.ToggleState.ToString() }
    return "none"
}

# Waits for the current tab's batch to end: no Stop button, and every row done (or failed).
function Wait-Batch($window, [int]$Rows, [double]$Seconds = 300) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    Start-Sleep -Milliseconds 500
    do {
        $stop = Find-Named $window "^Stop$" 0 "Button"
        $done = Count-Named $window "^$Tick"
        $failed = Count-Named $window "Failed"
        if ($null -eq $stop -and ($done + $failed) -ge $Rows) { return @{ Done = $done; Failed = $failed } }
        Start-Sleep -Milliseconds 500
    } while ((Get-Date) -lt $deadline)
    return @{ Done = (Count-Named $window "^$Tick"); Failed = (Count-Named $window "Failed"); TimedOut = $true }
}

function Quote([string[]]$paths) { $paths | ForEach-Object { '"' + (Resolve-Path $_).Path + '"' } }

$Exe = (Resolve-Path $Exe).Path
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path

# A fresh development instance whose tabs save under $Out (and that imports nothing).
$env:CONVERTFORM_DEV = $Dev
# A pretend update, for the update bar: nothing can be downloaded for it, so Install now fails safely.
$env:CONVERTFORM_FAKE_UPDATE = "9.9.9.9"
$data = Join-Path $env:LOCALAPPDATA "ConvertForm-dev-$Dev"
Remove-Item $data -Recurse -Force -ErrorAction SilentlyContinue
# The window's own state (its size, which headers are open) is kept apart from the settings.
Remove-Item (Join-Path $env:APPDATA "ConvertForm-dev-$Dev") -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $data | Out-Null
$settings = [ordered]@{
    imported = $true
    check_updates = $false
    images = @{ destination = @{ folder = (Join-Path $Out "images") } }
    audio = @{ destination = @{ folder = (Join-Path $Out "audio") } }
    video = @{ destination = @{ folder = (Join-Path $Out "video") }; options = @{ speed = 0 } }
}
$settings | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8 (Join-Path $data "settings.json")

$process = Start-Process $Exe -ArgumentList (Quote ($Images + $Audio)) -PassThru
$root = [System.Windows.Automation.AutomationElement]::RootElement
$title = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty, "ConvertForm (dev: $Dev)")
$window = $null
for ($i = 0; $i -lt 50 -and $null -eq $window; $i++) { Start-Sleep -Milliseconds 200; $window = $root.FindFirst($Tree::Children, $title) }
Check ($null -ne $window) "the window opens"
if ($null -eq $window) { exit 1 }

try {
    # Files from a second start go to the open window. First a long video, to stop part-way.
    $second = Start-Process $Exe -ArgumentList (Quote $LongVideo) -PassThru
    Check ($second.WaitForExit(15000) -and $second.ExitCode -eq 0) "a second start hands its files to the open window and exits"
    Check ($null -ne (Find-Named $window "^Video\s+1$" 10 "Button")) "the sent video arrives on the Video tab"
    [void](Click (Find-Named $window "^Video(\s+\d+)?$" 5 "Button") "the Video tab")
    [void](Click (Find-Named $window "^Convert 1 video" 10 "Button") "Convert the long video")
    [void](Find-Named $window "^Stop$" 10 "Button")
    Start-Sleep -Seconds 2
    [void](Click (Find-Named $window "^Stop$" 5 "Button") "Stop")
    Check ($null -ne (Find-Named $window "^Convert" 30 "Button")) "Video: Stop ends the batch"
    Check ($null -ne (Find-Named $window "^Canceled$" 5)) "Video: the stopped file shows Canceled"
    $leftovers = @(Get-ChildItem (Join-Path $Out "video") -Recurse -File -ErrorAction SilentlyContinue)
    Check ($leftovers.Count -eq 0) "Video: nothing half-written after Stop ($($leftovers.Count) files)"
    [void](Click (Find-Named $window "^Clear$" 5 "Button") "Clear")
    $third = Start-Process $Exe -ArgumentList (Quote $Video) -PassThru
    [void]$third.WaitForExit(15000)
    Check ($null -ne (Find-Named $window "^Video\s+$($Video.Count)$" 10 "Button")) "more sent videos arrive after Clear"

    foreach ($tab in @(@{ Name = "Images"; Files = $Images; Noun = "image" }, @{ Name = "Audio"; Files = $Audio; Noun = "audio file" }, @{ Name = "Video"; Files = $Video; Noun = "video" })) {
        $n = $tab.Files.Count
        [void](Click (Find-Named $window "^$($tab.Name)(\s+\d+)?$" 5 "Button") "the $($tab.Name) tab")
        $convert = Find-Named $window "^Convert $n $($tab.Noun)" 10 "Button"
        Check ($null -ne $convert) "$($tab.Name): $n files listed"
        [void](Click $convert "Convert on $($tab.Name)")
        $result = Wait-Batch $window $n
        Check ($result.Done -eq $n -and -not $result.TimedOut) "$($tab.Name): $($result.Done) of $n converted, $($result.Failed) failed"
        $folder = Join-Path $Out ($tab.Name.ToLower())
        $made = @(Get-ChildItem $folder -Recurse -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -notlike "*.cftmp.*" -and $_.Length -gt 0 })
        Check ($made.Count -eq $n) "$($tab.Name): $($made.Count) output files in $folder"
    }

    # Video, Advanced (the Video tab is open): a picture setting is listed and saved as it changes.
    [void](Click (Find-Named $window "^Advanced$" 5) "Video's Advanced")
    $mirror = Find-Named $window "^Mirror \(flip left to right\)$" 5
    Check ($null -ne $mirror -and (Toggle-State $mirror) -eq "Off") "Video, Advanced: Mirror is listed, off"
    [void](Click $mirror "Mirror")
    Check (Wait-Saved { param($s) $s.video.options.flip -eq $true }) "Video, Advanced: Mirror is saved when turned on"
    [void](Click $mirror "Mirror")
    # A file size instead of a quality, and the original where it is smaller.
    [void](Click (Find-Named $window "^File size$" 5 "Button") "File size")
    Check ($null -ne (Find-Named $window "^Each file\. The picture is made smaller" 5)) "Video: a file size can be asked for"
    $keep = Find-Named $window "^Keep the original if the result is larger$" 5
    Check ($null -ne $keep -and (Toggle-State $keep) -eq "Off") "Video: keeping smaller originals is offered, off"
    [void](Click $keep "Keep the original")
    Check (Wait-Saved { param($s) $s.video.options.rate_control -eq "Size" }) "Video: the file size is saved"
    Check (Wait-Saved { param($s) $s.video.destination.only_smaller -eq $true }) "Video: keeping smaller originals is saved"
    [void](Click $keep "Keep the original")
    [void](Click (Find-Named $window "^Quality$" 5 "Button") "Quality")

    # Settings: the FLAC level is chosen only after the warning.
    [void](Click (Find-Named $window "^$Gear$" 5 "Button") "Settings")
    $box = Find-Named $window "^Choose the compression level$" 10
    Check ((Toggle-State $box) -eq "Off") "Settings: the FLAC level switch starts off"
    [void](Click $box "the FLAC switch")
    Check ($null -ne (Find-Named $window "^Choose the FLAC compression level\?$" 5)) "Settings: turning it on warns first"
    Check ($null -ne (Find-Named $window "car stereos" 2)) "Settings: the warning names car stereos"
    [void](Click (Find-Named $window "^Keep level 5$" 5 "Button") "Keep level 5")
    $box = Find-Named $window "^Choose the compression level$" 10
    Check ((Toggle-State $box) -eq "Off") "Settings: Keep level 5 leaves it off"
    [void](Click $box "the FLAC switch")
    [void](Click (Find-Named $window "^Choose the level$" 5 "Button") "Choose the level")
    $box = Find-Named $window "^Choose the compression level$" 10
    Check ((Toggle-State $box) -eq "On") "Settings: Choose the level turns it on"
    [void](Click $box "the FLAC switch")
    $box = Find-Named $window "^Choose the compression level$" 10
    Check ((Toggle-State $box) -eq "Off") "Settings: turning it off needs no warning"
    [void](Click (Find-Named $window "^Close$" 5 "Button") "Close Settings")

    # The update bar: What's new in its own window, Install now in one click, Later hides the bar (Settings keeps it).
    Check ($null -ne (Find-Named $window "^ConvertForm 9\.9\.9\.9 is ready$" 5)) "Update: the bar says the update is ready"
    [void](Click (Find-Named $window "^What's new$" 5 "Button") "What's new")
    Check ($null -ne (Find-Named $window "^What's new in ConvertForm 9\.9\.9\.9$" 5)) "Update: What's new opens its own window"
    [void](Click (Find-Named $window "^Close$" 5 "Button") "Close What's new")
    Check ($null -eq (Find-Named $window "^What's new in ConvertForm" 1)) "Update: What's new closes"
    [void](Click (Find-Named $window "^Install now$" 5 "Button") "Install now")
    Check ($null -ne (Find-Named $window "^No downloadable update is available\.$" 10)) "Update: Install now starts at once (a pretend update stops safely)"
    [void](Click (Find-Named $window "^Later$" 5 "Button") "Later")
    Check ($null -eq (Find-Named $window "^Install now$" 1 "Button")) "Update: Later hides the bar"
    [void](Click (Find-Named $window "^$Gear$" 5 "Button") "Settings")
    Check ($null -ne (Find-Named $window "^Install 9\.9\.9\.9$" 5 "Button")) "Update: Settings still offers it after Later"
    [void](Click (Find-Named $window "^Close$" 5 "Button") "Close Settings")

    # About shows the version.
    [void](Click (Find-Named $window "^$Info$" 5 "Button") "About")
    Check ($null -ne (Find-Named $window "^ConvertForm \d+\.\d+" 5)) "About: shows the version"
    $close = Find-Named $window "^(Close|OK)$" 5 "Button"
    [void](Click $close "Close About")
}
finally {
    # Closes like the title bar's X; nothing is running, so the window just goes.
    [void]$process.CloseMainWindow()
    if (-not $process.WaitForExit(10000)) { Stop-Process -Id $process.Id -Force; Check $false "the window closes" } else { Check $true "the window closes" }
}

if ($script:failures.Count -gt 0) { Write-Host "$($script:failures.Count) check(s) failed"; exit 1 }
Write-Host "all checks passed"
exit 0

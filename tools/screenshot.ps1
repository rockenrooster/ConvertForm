# Screenshots ConvertForm's window from the screen (its OpenGL picture is invisible to PrintWindow). Starts a
# development instance (CONVERTFORM_DEV, its own settings), optionally with files to add, sizes the window, brings it
# to the front and saves a PNG.
#
#   pwsh tools\screenshot.ps1 -Out shot.png [-Exe target\release\ConvertForm.exe] [-Files a.jpg,b.mp4] [-Width 1280 -Height 800]
param(
    [Parameter(Mandatory)] [string]$Out,
    [string]$Exe = (Join-Path (Split-Path $PSScriptRoot -Parent) "target\release\ConvertForm.exe"),
    [string[]]$Files = @(),
    [int]$Width = 1280,
    [int]$Height = 800,
    [int]$SettleMs = 2500,
    [string]$Dev = "shot",
    # Keys to send after it settles (SendKeys syntax), e.g. "^a".
    [string]$Keys = ""
)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
if (-not ('ShotNative' -as [type])) {
    Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class ShotNative {
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Rect r);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int ht, bool repaint);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h, int attr, out Rect r, int size);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
}
'@
}
# Real pixels, as the app (per-monitor DPI aware) sees them.
[ShotNative]::SetProcessDpiAwarenessContext([IntPtr]::new(-4)) | Out-Null
$env:CONVERTFORM_DEV = $Dev
$arguments = @($Files | ForEach-Object { '"' + $_ + '"' }) -join ' '
$process = if ($arguments) { Start-Process $Exe -ArgumentList $arguments -PassThru } else { Start-Process $Exe -PassThru }
Remove-Item Env:CONVERTFORM_DEV
try {
    $deadline = (Get-Date).AddSeconds(20)
    while ($process.MainWindowHandle -eq 0 -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 100; $process.Refresh() }
    $hwnd = $process.MainWindowHandle
    if ($hwnd -eq 0) { throw "No window appeared." }
    [ShotNative]::ShowWindow($hwnd, 9) | Out-Null
    [ShotNative]::MoveWindow($hwnd, 40, 40, $Width, $Height, $true) | Out-Null
    [ShotNative]::SetForegroundWindow($hwnd) | Out-Null
    Start-Sleep -Milliseconds $SettleMs
    if ($Keys) { [System.Windows.Forms.SendKeys]::SendWait($Keys); Start-Sleep -Milliseconds 800 }
    # The visible frame (DWMWA_EXTENDED_FRAME_BOUNDS = 9), without the invisible resize borders.
    $rect = New-Object ShotNative+Rect
    if ([ShotNative]::DwmGetWindowAttribute($hwnd, 9, [ref]$rect, 16) -ne 0) { [ShotNative]::GetWindowRect($hwnd, [ref]$rect) | Out-Null }
    $w = $rect.Right - $rect.Left; $h = $rect.Bottom - $rect.Top
    $bitmap = New-Object System.Drawing.Bitmap $w, $h
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $graphics.CopyFromScreen($rect.Left, $rect.Top, 0, 0, (New-Object System.Drawing.Size $w, $h))
    $bitmap.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
    $graphics.Dispose(); $bitmap.Dispose()
    Write-Host "Saved $Out ($w x $h)"
}
finally {
    if (-not $process.HasExited) { $process.CloseMainWindow() | Out-Null; Start-Sleep -Milliseconds 800 }
    if (-not $process.HasExited) { $process.Kill() }
}

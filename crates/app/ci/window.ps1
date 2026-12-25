# The main window comes back where it was, and as large, after a normal end of the program.
#   window.ps1 PROGRAM FILE [options of the program]
$ErrorActionPreference = "Stop"
$program, $image, $options = $args
$work = Join-Path ([IO.Path]::GetTempPath()) "viewer-window-$PID"
New-Item -ItemType Directory $work | Out-Null
$options = @($options) + @("--library", (Join-Path $work "library"))
$file = "$env:LOCALAPPDATA/Viewer/viewer-window.json"
Remove-Item $file -ErrorAction SilentlyContinue
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class Win {
  [StructLayout(LayoutKind.Sequential)] public struct Rect { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct Placement {
    public int Length, Flags, Show, MinX, MinY, MaxX, MaxY; public Rect Normal; }
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr w, int x, int y, int wide, int high, bool paint);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr w, int how);
  [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr w);
  [DllImport("user32.dll")] public static extern bool GetWindowPlacement(IntPtr w, ref Placement p);
}
"@
$running = @()

function Test-Window($p) {
    $place = New-Object Win+Placement
    $place.Length = [Runtime.InteropServices.Marshal]::SizeOf($place)
    if ($p.MainWindowHandle -eq 0 -or ![Win]::GetWindowPlacement($p.MainWindowHandle, [ref]$place)) { return $false }
    $n = $place.Normal
    ($n.R - $n.L -ge 100) -and ($n.B - $n.T -ge 100)
}

function Start-Main {
    $p = Start-Process $program $options -PassThru
    $null = $p.Handle
    $script:running += $p
    foreach ($i in 1..120) {
        Start-Sleep -Milliseconds 500
        $p.Refresh()
        if ($p.HasExited) { throw "it ended with $($p.ExitCode)" }
        # Until the window is shown, Windows names a helper of winit, which has nearly no size.
        if (Test-Window $p) { Start-Sleep 3; $p.Refresh(); return $p }
    }
    throw "no window"
}

function Close-Main($p) {
    $null = $p.CloseMainWindow()
    if (!$p.WaitForExit(30000)) { throw "it did not end" }
    if ($p.ExitCode -ne 0) { throw "exit code $($p.ExitCode)" }
}

# Whether it fills the screen, and its place when it does not.
function Test-Place($p, $full, $wanted) {
    $place = New-Object Win+Placement
    $place.Length = [Runtime.InteropServices.Marshal]::SizeOf($place)
    if (![Win]::GetWindowPlacement($p.MainWindowHandle, [ref]$place)) { throw "no placement" }
    $n = $place.Normal
    $now = @($n.L, $n.T, $n.R, $n.B)
    $zoomed = [Win]::IsZoomed($p.MainWindowHandle)
    "maximised $zoomed, else at $now; wanted $full, $wanted"
    if ($zoomed -ne $full) { throw "maximised: $zoomed" }
    foreach ($i in 0..3) {
        if ($wanted -and [Math]::Abs($now[$i] - $wanted[$i]) -gt 2) { throw "another place" }
    }
    if ($n.L -lt 0 -or $n.T -lt 0 -or $n.L -gt 600 -or $n.T -gt 400) { throw "not on the screen" }
    if ($n.R - $n.L -lt 480 -or $n.B - $n.T -lt 360) { throw "too small" }
}

try {
    $wanted = @(50, 30, 890, 670)
    $p = Start-Main
    Test-Place $p $false $null
    $null = [Win]::MoveWindow($p.MainWindowHandle, 50, 30, 840, 640, $true)
    Start-Sleep 1
    Close-Main $p
    Get-Content $file

    $p = Start-Main
    Test-Place $p $false $wanted
    $null = [Win]::ShowWindow($p.MainWindowHandle, 3)
    Start-Sleep 2
    # Another start hands its file over and ends, and the window stays as it is.
    $other = Start-Process $program (@($options) + @($image)) -PassThru
    $null = $other.Handle
    if (!$other.WaitForExit(60000)) { throw "the second start goes on" }
    if ($other.ExitCode -ne 0) { throw "exit code $($other.ExitCode) of the second start" }
    Start-Sleep 3
    Test-Place $p $true $wanted
    Close-Main $p
    Get-Content $file

    $p = Start-Main
    Test-Place $p $true $wanted
    Close-Main $p

    # The monitor is gone.
    '{"normal":[9000,200,9900,900],"dpi":96,"maximised":false}' | Set-Content $file
    $p = Start-Main
    Test-Place $p $false $null
    Close-Main $p
    "the window comes back"
} finally {
    foreach ($p in $running) {
        if (!$p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
    }
    Remove-Item $file -ErrorAction SilentlyContinue
}

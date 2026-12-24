# Installs, starts, upgrades and removes the program like a person would, and checks what is
# left. Works in Windows PowerShell 5.1 and later. It refuses to run where the program or
# its data are already, so it cannot harm a real library.
param(
  [Parameter(Mandatory = $true)][string]$Setup,
  # An installer with an older version and another program file.
  [Parameter(Mandatory = $true)][string]$OldSetup,
  # Folder with made-up DICOM files.
  [Parameter(Mandatory = $true)][string]$Data,
  [string]$Out = "installer-test",
  # Also installs for a new user without administrator rights. Creates an account and
  # deletes it again; for CI only.
  [switch]$StandardUser
)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing
$product = Get-Content "$PSScriptRoot/product.json" -Raw | ConvertFrom-Json
$Setup = (Resolve-Path $Setup).Path
$OldSetup = (Resolve-Path $OldSetup).Path
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path

$name = $product.name
$folder = "$env:LOCALAPPDATA\Programs\$name"
$exe = "$folder\$($product.exe)"
$shortcut = "$([Environment]::GetFolderPath('Programs'))\$name.lnk"
# From default_library() in crates/app/src/settings.rs.
$user = "$env:LOCALAPPDATA\Viewer"
$classes = "HKCU:\Software\Classes"
$entry = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{$($product.app_guid)}_is1"

function Step($text) { Write-Host "== $text" }
function Check($what, $ok) {
  if (-not $ok) { throw "FAILED: $what" }
  Write-Host "ok  $what"
}
function Run($file, $arguments) {
  $p = Start-Process $file -ArgumentList $arguments -PassThru
  $null = $p.Handle
  if (-not $p.WaitForExit(300000)) { Stop-Process -Id $p.Id; throw "$file did not end" }
  $p.ExitCode
}
function Install($file, $log) {
  Run $file @("/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/LOG=`"$Out\$log.log`"")
}
function Uninstall($log) {
  Run "$folder\unins000.exe" @("/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/LOG=`"$Out\$log.log`"")
}
function Wait-For($seconds, $condition) {
  $until = (Get-Date).AddSeconds($seconds)
  while (-not (& $condition)) {
    if ((Get-Date) -gt $until) { return $false }
    Start-Sleep -Milliseconds 300
  }
  $true
}
# The window alone. GitHub's Arm machine shows a page of Windows above everything.
function Save-Window($handle, $file) {
  $r = New-Object Native+Rect
  $null = [Native]::GetWindowRect($handle, [ref]$r)
  $i = New-Object System.Drawing.Bitmap ($r.Right - $r.Left), ($r.Bottom - $r.Top)
  $g = [System.Drawing.Graphics]::FromImage($i)
  $dc = $g.GetHdc()
  # 2: also what is drawn by the graphics card.
  $done = [Native]::PrintWindow($handle, $dc, 2)
  $g.ReleaseHdc($dc)
  $g.Dispose()
  $i.Save("$Out\$file.png", [System.Drawing.Imaging.ImageFormat]::Png)
  $i.Dispose()
  Check "picture $file.png" $done
}
function Value($key, $value) {
  if (-not (Test-Path $key)) { return $null }
  (Get-Item $key).GetValue($value, $null)
}
function Fingerprint {
  Get-ChildItem $user -Recurse -File -Force | Sort-Object FullName |
    ForEach-Object { "$($_.FullName) $((Get-FileHash $_.FullName).Hash)" }
}
function Check-Installed($version) {
  Check "the program is in $folder" (Test-Path $exe)
  Check "no DLL lies beside it" (-not (Get-ChildItem $folder -Recurse -Filter *.dll))
  foreach ($file in "LGPL-3.0.txt", "GPL-3.0.txt", "NOTICE.txt", "Libraries.txt", "Rust-library.html") {
    Check "licence file $file" ((Get-Item "$folder\Licences\$file").Length -gt 1000)
  }
  $info = (Get-Item $exe).VersionInfo
  Check "the program file says '$($info.FileDescription)' $($info.FileVersion) by '$($info.CompanyName)'" (
    $info.FileDescription -eq $name -and $info.ProductName -eq $name -and
    $info.CompanyName -eq $product.publisher -and $info.OriginalFilename -eq $product.exe -and
    $info.FileVersion -match "^\d+\.\d+\.\d+")
  $target = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut).TargetPath
  Check "the Start menu entry starts it" ($target -eq $exe)
  Check "installed apps shows '$name' $version by '$($product.publisher)'" (
    (Value $entry "DisplayName") -eq $name -and (Value $entry "DisplayVersion") -eq $version -and
    (Value $entry "Publisher") -eq $product.publisher)
  Check "with an uninstall command" ((Value $entry "UninstallString") -eq "`"$folder\unins000.exe`"")
  $same = @(Get-ChildItem (Split-Path $entry) | Where-Object { $_.GetValue("DisplayName") -eq $name })
  Check "once only" ($same.Count -eq 1)
  Check "'Open with' of .dcm has an entry" ((Get-Item "$classes\.dcm\OpenWithProgids").Property -contains $product.prog_id)
  $command = Value "$classes\$($product.prog_id)\shell\open\command" ""
  Check "its command is $command" ($command -eq "`"$exe`" `"%1`"")
}
function Check-Removed {
  Check "the program folder is gone" (Wait-For 20 { -not (Test-Path $folder) })
  Check "the Start menu entry is gone" (-not (Test-Path $shortcut))
  Check "the entry in installed apps is gone" (-not (Test-Path $entry))
  Check "the file type is gone" (-not (Test-Path "$classes\$($product.prog_id)"))
}
function Test-GpuInfo($log) {
  # The program answers in its own words that it runs here.
  $p = Start-Process $exe -ArgumentList "--gpu-info" -PassThru -NoNewWindow `
    -RedirectStandardOutput "$Out\$log.txt" -RedirectStandardError "$Out\$log.err.txt"
  $null = $p.Handle
  if (-not $p.WaitForExit(300000)) { Stop-Process -Id $p.Id; throw "--gpu-info did not end" }
  Get-Content "$Out\$log.txt" | Select-Object -First 5 | ForEach-Object { Write-Host "    $_" }
  Check "the installed program answers --gpu-info (exit code $($p.ExitCode))" (
    $p.ExitCode -eq 0 -and (Select-String -Quiet "viewer-app .* on windows" "$Out\$log.txt"))
}

Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class Native {
  public struct Rect { public int Left, Top, Right, Bottom; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Rect rect);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr dc, uint flags);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)]
  static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string kind, string text);
  [DllImport("user32.dll")] static extern IntPtr SendMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
  // Presses a button, wherever it is in the window.
  public static bool Press(IntPtr parent, string text) {
    IntPtr button = FindWindowEx(parent, IntPtr.Zero, null, text);
    if (button != IntPtr.Zero) { SendMessage(button, 0xF5, IntPtr.Zero, IntPtr.Zero); return true; }
    for (IntPtr child = IntPtr.Zero; (child = FindWindowEx(parent, child, null, null)) != IntPtr.Zero;)
      if (Press(child, text)) return true;
    return false;
  }
}
"@

# What Windows itself offers under "Open with".
Add-Type @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class OpenWith {
  [ComImport, Guid("F04061AC-1659-4a3f-A954-775AA57FC083"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  interface IAssocHandler {
    [PreserveSig] int GetName([MarshalAs(UnmanagedType.LPWStr)] out string name);
    [PreserveSig] int GetUIName([MarshalAs(UnmanagedType.LPWStr)] out string name);
  }
  [ComImport, Guid("973810ae-9599-4b88-9e4d-6ee98c9552da"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  interface IEnumAssocHandlers {
    [PreserveSig] int Next(uint count, out IAssocHandler handler, out uint fetched);
  }
  [DllImport("shell32.dll", CharSet = CharSet.Unicode, PreserveSig = false)]
  static extern void SHAssocEnumHandlers(string extension, int filter, out IEnumAssocHandlers handlers);
  public static string[] List(string extension) {
    IEnumAssocHandlers all;
    SHAssocEnumHandlers(extension, 0, out all);
    var names = new List<string>();
    IAssocHandler one;
    uint got;
    while (all.Next(1, out one, out got) == 0 && got == 1) {
      string file, shown;
      one.GetName(out file);
      one.GetUIName(out shown);
      names.Add(shown + " = " + file);
    }
    return names.ToArray();
  }
}
"@

foreach ($path in $folder, $user, $entry, "$classes\$($product.prog_id)", $shortcut) {
  if (Test-Path $path) { throw "$path exists. This test runs only where the program was never used." }
}
if (Test-Path "$classes\.dcm") { throw "$classes\.dcm exists. This test needs a user without programs for .dcm." }
$version = [regex]::Match((Split-Path $Setup -Leaf), "\d+\.\d+\.\d+").Value
$oldVersion = [regex]::Match((Split-Path $OldSetup -Leaf), "\d+\.\d+\.\d+").Value
Write-Host "Windows $([Environment]::OSVersion.Version), $env:PROCESSOR_ARCHITECTURE, $Setup, $OldSetup"

Step "The window of setup"
$p = Start-Process $Setup -PassThru
$window = $null
$found = Wait-For 90 {
  $script:window = Get-Process | Where-Object { $_.MainWindowTitle -like "Setup*$name*" } | Select-Object -First 1
  $null -ne $script:window
}
Start-Sleep -Seconds 2
Check "setup shows its window '$($window.MainWindowTitle)'" $found
Save-Window $window.MainWindowHandle "setup-1"
Check "it has a button Next" ([Native]::Press($window.MainWindowHandle, "&Next"))
Start-Sleep -Seconds 1
Save-Window $window.MainWindowHandle "setup-2"
# Both belong to the setup started above; nothing has been installed yet.
Stop-Process -Id $window.Id, $p.Id -ErrorAction SilentlyContinue
Check "nothing was installed" (-not (Test-Path $folder))

Step "Install and remove for a user without any program for .dcm"
Check "silent install" ((Install $Setup "install-first") -eq 0)
Check-Installed $version
Check "setup made no library" (-not (Test-Path $user))
Check "uninstall" ((Uninstall "uninstall-first") -eq 0)
Check-Removed
Check "nothing about .dcm is left" (-not (Test-Path "$classes\.dcm"))

Step "Install the older version beside another program for .dcm"
$null = New-Item "$classes\.dcm\OpenWithProgids" -Force
Set-Item "$classes\.dcm" "OtherViewer.File"
$null = New-ItemProperty "$classes\.dcm\OpenWithProgids" -Name "OtherViewer.File" -Value ""
Check "silent install" ((Install $OldSetup "install-old") -eq 0)
Check-Installed $oldVersion
Check "the default program for .dcm is still the other one" ((Value "$classes\.dcm" "") -eq "OtherViewer.File")
$offered = [OpenWith]::List(".dcm")
$offered | ForEach-Object { Write-Host "    Windows offers: $_" }
Check "Windows offers the program for .dcm" (@($offered | Where-Object { $_ -like "*$exe" }).Count -eq 1)
Test-GpuInfo "gpu-info-old"
$oldHash = (Get-FileHash $exe).Hash

Step "Open a file with the registered command"
$file = Get-ChildItem $Data -Recurse -File -Filter *.dcm | Where-Object Length -gt 10000 | Select-Object -First 1
$copy = "$Out\a file.dcm"
Copy-Item $file.FullName $copy
$command = Value "$classes\$($product.prog_id)\shell\open\command" ""
$null = $command -match '^"([^"]+)" (.*)$'
$program, $rest = $Matches[1], $Matches[2]
$viewer = Start-Process $program -ArgumentList $rest.Replace("%1", $copy) -PassThru
$null = $viewer.Handle
$stored = Wait-For 120 { $viewer.HasExited -or (Get-ChildItem "$user\Library\files" -Recurse -Filter *.dcm -ErrorAction SilentlyContinue) }
Start-Sleep -Seconds 5
Check "the program runs" (-not $viewer.HasExited)
$viewer.Refresh()
Save-Window $viewer.MainWindowHandle "opened-file"
Check "the file is in the library" ($stored -and @(Get-ChildItem "$user\Library\files" -Recurse -Filter *.dcm).Count -eq 1)
$file = Get-ChildItem $Data -Recurse -File -Filter *.dcm | Where-Object Length -gt 10000 | Select-Object -Skip 1 -First 1
Copy-Item $file.FullName "$Out\another file.dcm"
$code = Run $program $rest.Replace("%1", "$Out\another file.dcm")
Check "a second start ends at once (exit code $code)" ($code -eq 0)
Check "the running program takes its file" (Wait-For 60 { @(Get-ChildItem "$user\Library\files" -Recurse -Filter *.dcm).Count -eq 2 })
Check "the program still runs" (-not $viewer.HasExited)

Step "Upgrade and uninstall while it runs"
$code = Install $Setup "upgrade-running"
Check "the upgrade refuses (exit code $code)" ($code -eq 7)
$code = Uninstall "uninstall-running"
Check "the uninstall refuses (exit code $code)" ($code -ne 0)
$viewer.Refresh()
Check "the program still runs" (-not $viewer.HasExited)
Check-Installed $oldVersion
$null = $viewer.CloseMainWindow()
Check "it closes when asked" ($viewer.WaitForExit(60000))

Step "Files of the user"
foreach ($file in "Library\my notes.txt", "Library\incoming\waiting.dcm", "logs\viewer.log", "settings.json") {
  $null = New-Item -ItemType Directory -Force (Split-Path "$user\$file")
  Set-Content "$user\$file" "belongs to the user: $file"
}
$before = Fingerprint
Write-Host "    $(@($before).Count) files in $user"

Step "Upgrade"
Check "silent install over $oldVersion" ((Install $Setup "upgrade") -eq 0)
Check-Installed $version
Check "the program file is the new one" ((Get-FileHash $exe).Hash -ne $oldHash)
Check "the default program for .dcm is still the other one" ((Value "$classes\.dcm" "") -eq "OtherViewer.File")
Test-GpuInfo "gpu-info-new"
Check "the files of the user are unchanged" (-not (Compare-Object $before (Fingerprint)))

Step "Uninstall"
Check "silent uninstall" ((Uninstall "uninstall") -eq 0)
Check-Removed
Check "the files of the user are unchanged" (-not (Compare-Object $before (Fingerprint)))
Check "the other program for .dcm is unchanged" (
  (Value "$classes\.dcm" "") -eq "OtherViewer.File" -and
  "$((Get-Item "$classes\.dcm\OpenWithProgids").Property)" -eq "OtherViewer.File")
Remove-Item -Recurse "$classes\.dcm"

if ($StandardUser) {
  Step "Install without administrator rights"
  $account = "installer-test"
  $password = ConvertTo-SecureString "Aa1!$([guid]::NewGuid())" -AsPlainText -Force
  $null = New-LocalUser $account -Password $password
  $shared = "$env:PUBLIC\installer-test"
  $temp = $env:TEMP
  try {
    Add-LocalGroupMember -SID "S-1-5-32-545" -Member $account
    $null = New-Item -ItemType Directory $shared
    $null = icacls $shared /grant "${account}:(OI)(CI)M"
    Copy-Item $Setup "$shared\setup.exe"
    # The new process gets the variables of this one, and may not write to our TEMP.
    $env:TEMP = $env:TMP = $shared
    $who = New-Object System.Management.Automation.PSCredential $account, $password
    $p = Start-Process "$shared\setup.exe" -ArgumentList "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/LOG=$shared\setup.log" `
      -Credential $who -LoadUserProfile -WorkingDirectory $shared -PassThru
    $null = $p.Handle
    if (-not $p.WaitForExit(300000)) { Stop-Process -Id $p.Id; throw "setup did not end" }
    if (Test-Path "$shared\setup.log") { Copy-Item "$shared\setup.log" "$Out\standard-user.log" }
    Check "silent install as a standard user (exit code $($p.ExitCode))" ($p.ExitCode -eq 0)
    $log = Get-Content "$Out\standard-user.log" -Raw
    Check "setup ran as '$account' without administrator rights" (
      $log -match "User privileges: None" -and $log -match "Administrative install mode: No")
    $theirs = "$(Split-Path $env:USERPROFILE)\$account\AppData\Local\Programs\$name\$($product.exe)"
    Check "the program is in $theirs" (Test-Path $theirs)
  } finally {
    $env:TEMP = $env:TMP = $temp
    Remove-LocalUser $account
    Remove-Item -Recurse -Force $shared -ErrorAction SilentlyContinue
  }
}
Write-Host "PASSED: all steps, $(Split-Path $Setup -Leaf) on $env:PROCESSOR_ARCHITECTURE"

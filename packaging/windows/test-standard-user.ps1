# Installs, starts and removes the program as a new user without administrator rights.
# Must be started by an administrator: it makes the account and deletes it again. For CI
# only. Everything between runs as the new user, with the variables of a normal sign-in.
param(
  [Parameter(Mandatory = $true)][string]$Setup,
  [string]$Out = "installer-test",
  # Set by this script when it starts itself as the new user.
  [switch]$AsUser
)
$ErrorActionPreference = "Stop"
$product = Get-Content "$PSScriptRoot/product.json" -Raw | ConvertFrom-Json
$name = $product.name
function Check($what, $ok) {
  if (-not $ok) { throw "FAILED: $what" }
  Write-Host "ok  $what"
}

if ($AsUser) {
  $me = [Security.Principal.WindowsIdentity]::GetCurrent()
  $admins = New-Object Security.Principal.SecurityIdentifier "S-1-5-32-544"
  Write-Host "    user $($me.Name)"
  foreach ($variable in "USERPROFILE", "LOCALAPPDATA", "TEMP") {
    Write-Host "    $variable $([Environment]::GetEnvironmentVariable($variable))"
  }
  $local = [Environment]::GetFolderPath("LocalApplicationData")
  Write-Host "    Windows says local application data is '$local'"
  # Also not as a member who could ask for the rights: that group would be listed as denied.
  Check "this user is no administrator" (
    -not (New-Object Security.Principal.WindowsPrincipal $me).IsInRole($admins) -and
    -not (whoami /groups | Select-String -SimpleMatch "S-1-5-32-544"))
  Check "the profile is loaded" (Test-Path "Registry::HKEY_USERS\$($me.User)\Software")
  Check "Windows uses the profile of this user" ($local -eq "$env:USERPROFILE\AppData\Local" -and
    $env:USERPROFILE -like "*\$($me.Name.Split('\')[1])*")

  function Run($file, $arguments) {
    $p = Start-Process $file -ArgumentList $arguments -PassThru
    $null = $p.Handle
    if (-not $p.WaitForExit(300000)) { Stop-Process -Id $p.Id; throw "$file did not end" }
    $p.ExitCode
  }
  # A program that wants more rights says so in its manifest, and Windows then asks.
  function Check-Manifest($file) {
    $text = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($file))
    Check "$(Split-Path $file -Leaf) asks for no elevation" ($text -notmatch "requireAdministrator|highestAvailable")
  }
  $folder = "$local\Programs\$name"
  $exe = "$folder\$($product.exe)"
  $entry = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{$($product.app_guid)}_is1"
  $shortcut = "$([Environment]::GetFolderPath('Programs'))\$name.lnk"
  $silent = "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"

  Check-Manifest $Setup
  $code = Run $Setup ($silent + "/LOG=`"$Out\standard-user-install.log`"")
  Check "silent install (exit code $code)" ($code -eq 0)
  $log = Get-Content "$Out\standard-user-install.log" -Raw
  Check "setup had no administrator rights" ($log -match "User privileges: None")
  Check "it installed for this user only" ($log -match "Administrative install mode: No")
  Check "the program is $exe" (Test-Path $exe)
  Check "it belongs to this user" ((Get-Acl $exe).Owner -eq $me.Name)
  Check "installed apps of this user has an entry" (Test-Path $entry)
  Check "the Start menu entry is $shortcut" (Test-Path $shortcut)
  Check-Manifest $exe
  $p = Start-Process $exe -ArgumentList "--gpu-info" -PassThru -NoNewWindow `
    -RedirectStandardOutput "$Out\standard-user-gpu-info.txt" -RedirectStandardError "$Out\standard-user-gpu-info.err.txt"
  $null = $p.Handle
  if (-not $p.WaitForExit(300000)) { Stop-Process -Id $p.Id; throw "--gpu-info did not end" }
  $first = Get-Content "$Out\standard-user-gpu-info.txt" | Select-Object -First 1
  Check "it starts and says '$first' (exit code $($p.ExitCode))" (
    $p.ExitCode -eq 0 -and $first -match "viewer-app .* on windows")
  Check-Manifest "$folder\unins000.exe"
  $code = Run "$folder\unins000.exe" ($silent + "/LOG=`"$Out\standard-user-uninstall.log`"")
  Check "silent uninstall (exit code $code)" ($code -eq 0)
  for ($i = 0; $i -lt 60 -and (Test-Path $folder); $i++) { Start-Sleep -Milliseconds 300 }
  Check "program, Start menu entry and entry in installed apps are gone" (
    -not (Test-Path $folder) -and -not (Test-Path $shortcut) -and -not (Test-Path $entry))
  return
}

# Start-Process -Credential hands the variables of the administrator to the new process.
# Windows then looks for the folders of the user in the administrator's profile, and
# denies access. Without an environment, this call makes the one of the user.
Add-Type @"
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
public static class Logon {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
  struct Startup {
    public int Size; public string Reserved, Desktop, Title;
    public int X, Y, Width, Height, CharsX, CharsY, Fill, Flags;
    public short Show, Reserved2; public IntPtr Reserved3, In, Out, Err;
  }
  [StructLayout(LayoutKind.Sequential)]
  struct Info { public IntPtr Process, Thread; public int ProcessId, ThreadId; }
  [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern bool CreateProcessWithLogonW(string user, string domain, string password, int logon,
    string program, System.Text.StringBuilder command, int flags, IntPtr environment, string folder,
    ref Startup startup, out Info info);
  [DllImport("kernel32.dll")] static extern uint WaitForSingleObject(IntPtr handle, uint ms);
  [DllImport("kernel32.dll")] static extern bool GetExitCodeProcess(IntPtr process, out int code);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
  // The exit code, or -1 after the time limit.
  public static int Run(string user, string password, string command, string folder, uint ms) {
    var startup = new Startup();
    startup.Size = Marshal.SizeOf(startup);
    Info info;
    // 1: with the profile. 0x08000000: no console window.
    if (!CreateProcessWithLogonW(user, ".", password, 1, null, new System.Text.StringBuilder(command),
        0x08000000, IntPtr.Zero, folder, ref startup, out info))
      throw new Win32Exception(Marshal.GetLastWin32Error());
    int code = -1;
    if (WaitForSingleObject(info.Process, ms) == 0) GetExitCodeProcess(info.Process, out code);
    CloseHandle(info.Thread);
    CloseHandle(info.Process);
    return code;
  }
}
"@
Write-Host "== Install without administrator rights"
New-Item -ItemType Directory -Force $Out | Out-Null
$account = "installer-test"
$password = "Aa1!$([guid]::NewGuid())"
$shared = "$env:PUBLIC\installer-test"
$null = New-LocalUser $account -Password (ConvertTo-SecureString $password -AsPlainText -Force)
try {
  Add-LocalGroupMember -SID "S-1-5-32-545" -Member $account
  $null = New-Item -ItemType Directory $shared
  $null = icacls $shared /grant "${account}:(OI)(CI)M"
  Copy-Item $Setup "$shared\setup.exe"
  Copy-Item "$PSScriptRoot\product.json", $PSCommandPath $shared
  $script = "$shared\$(Split-Path $PSCommandPath -Leaf)"
  $command = "cmd.exe /c powershell.exe -NoProfile -ExecutionPolicy Bypass -File $script " +
    "-Setup $shared\setup.exe -Out $shared -AsUser > $shared\standard-user.txt 2>&1"
  $code = [Logon]::Run($account, $password, $command, $shared, 900000)
  Get-Content "$shared\standard-user.txt" | ForEach-Object { Write-Host $_ }
  if ($code -ne 0) {
    # Why, in the words of setup.
    Get-ChildItem $shared -Filter *.log | ForEach-Object {
      Write-Host "-- $($_.Name)"
      Get-Content $_.FullName -Tail 60 | ForEach-Object { Write-Host $_ }
    }
    throw "FAILED: install as a standard user (exit code $code)"
  }
} finally {
  Copy-Item "$shared\standard-user*" $Out -ErrorAction SilentlyContinue
  Remove-LocalUser $account
  Remove-Item -Recurse -Force $shared -ErrorAction SilentlyContinue
}
Write-Host "PASSED: install, start and uninstall without administrator rights on $env:PROCESSOR_ARCHITECTURE"

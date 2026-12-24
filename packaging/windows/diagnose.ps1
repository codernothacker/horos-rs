# TEMPORARY. What a process of another user sees when it gets the variables of the
# administrator (A), the same with only USERPROFILE corrected (B), run by Start-Process.
param([string]$Setup)
$ErrorActionPreference = "Stop"
$account = "diagnose"; $password = ConvertTo-SecureString "Aa1!$([guid]::NewGuid())" -AsPlainText -Force
$null = New-LocalUser $account -Password $password
Add-LocalGroupMember -SID "S-1-5-32-545" -Member $account
$shared = "$env:PUBLIC\diagnose"; $null = New-Item -ItemType Directory $shared
$null = icacls $shared /grant "${account}:(OI)(CI)M"
Copy-Item $Setup "$shared\setup.exe"
@'
param($Label)
$s = $PSScriptRoot
& {
  "== $Label as $(whoami)"
  "USERPROFILE $env:USERPROFILE"; "LOCALAPPDATA $env:LOCALAPPDATA"; "TEMP $env:TEMP"
  $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
  "profile loaded: $(Test-Path "Registry::HKEY_USERS\$sid\Software")"
  "profile folder: $((Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$sid").ProfileImagePath)"
  $k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders")
  "Local AppData in the registry: $($k.GetValue("Local AppData", $null, "DoNotExpandEnvironmentNames"))"
  Add-Type 'using System; using System.Runtime.InteropServices; public static class K { [DllImport("shell32.dll")] public static extern int SHGetKnownFolderPath(ref Guid id, uint flags, IntPtr token, out IntPtr path); }'
  foreach ($flags in 0x8000, 0x4000) {
    $id = [guid]"F1B32785-6FBA-4FCF-9D55-7B8E7F157091"; $p = [IntPtr]::Zero
    $r = [K]::SHGetKnownFolderPath([ref]$id, $flags, [IntPtr]::Zero, [ref]$p)
    "SHGetKnownFolderPath flags 0x{0:x}: 0x{1:x8} {2}" -f $flags, $r, $(if ($p -ne [IntPtr]::Zero) { [Runtime.InteropServices.Marshal]::PtrToStringUni($p) })
  }
  $q = Start-Process "$s\setup.exe" "/VERYSILENT /SUPPRESSMSGBOXES /LOG=$s\setup-$Label.log" -PassThru -Wait
  "setup exit code $($q.ExitCode)"
} *> "$s\$Label.txt"
'@ | Set-Content "$shared\inner.ps1"
$who = New-Object PSCredential $account, $password
$old = $env:TEMP, $env:USERPROFILE
$env:TEMP = $env:TMP = $shared
foreach ($label in "A", "B") {
  if ($label -eq "B") { $env:USERPROFILE = "$(Split-Path $old[1])\$account" }
  $p = Start-Process powershell.exe "-NoProfile -ExecutionPolicy Bypass -File $shared\inner.ps1 $label" -Credential $who -LoadUserProfile -WorkingDirectory $shared -PassThru
  $null = $p.Handle; $null = $p.WaitForExit(240000)
  Get-Content "$shared\$label.txt"
  if (Test-Path "$shared\setup-$label.log") { Get-Content "$shared\setup-$label.log" | Select-String "Warning|error|privileges|constant|succeeded" }
}
$env:TEMP = $env:TMP = $old[0]; $env:USERPROFILE = $old[1]
Remove-LocalUser $account

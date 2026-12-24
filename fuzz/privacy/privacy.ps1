# Used by .github/workflows/security.yml: goes through the viewer with made-up patients whose
# data are unusual words, and looks for these words in all that it leaves behind.
#   privacy.ps1 PART     base, pacs, mpr or restart, as in app-flow.yml
param([string]$part)
. crates/app/ci/windows.ps1
$of = if ($part -eq "restart") { "base" } else { $part }
target/release/examples/make_test_data.exe $of data
if ($LASTEXITCODE -ne 0) { throw "no data" }
$marked = @("data") + @("data-archive" | Where-Object { Test-Path $_ })
python fuzz/privacy/check.py mark $marked
if ($LASTEXITCODE -ne 0) { throw "nothing was marked" }
if ($part -eq "pacs") {
  # DCMTK for Windows does not know the option -s. Can go when pacs.ps1 is without it.
  (Get-Content crates/app/ci/pacs.ps1 -Raw).Replace('"-s", ', '') | Set-Content pacs.ps1
  . ./pacs.ps1
  Get-Content $env:GITHUB_ENV | Where-Object { $_ -like "VIEWER_FLOW_*" } | ForEach-Object {
    $name, $value = $_ -split "=", 2
    Set-Item "env:$name" $value
  }
}
# People name folders after patients.
New-Item -ItemType Directory qzwfolder, out/flow -Force | Out-Null
Move-Item data qzwfolder/data
"" | Set-Content start.txt

Add-Type @"
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class Titles {
  delegate bool Each(IntPtr w, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(Each e, IntPtr l);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr w, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr w, out uint p);
  public static List<string> Of(uint process) {
    var all = new List<string>();
    EnumWindows((w, l) => {
      uint p; GetWindowThreadProcessId(w, out p);
      var s = new StringBuilder(1000);
      if (p == process && GetWindowText(w, s, 1000) > 0) all.Add(s.ToString());
      return true;
    }, IntPtr.Zero);
    return all;
  }
}
"@
$titles = @{}
function Watch-Viewer($arguments, $log, $minutes) {
  $p = Start-Viewer $arguments $log
  $until = (Get-Date).AddMinutes($minutes)
  while (-not $p.HasExited -and (Get-Date) -lt $until) {
    # After a lost device the program starts itself again under another number.
    foreach ($viewer in Get-Process viewer-app -ErrorAction SilentlyContinue) {
      foreach ($t in [Titles]::Of($viewer.Id)) { $script:titles[$t] = 1 }
    }
    Start-Sleep -Milliseconds 200
  }
  if (-not $p.HasExited) { $p.Kill(); throw "time limit of $log" }
  $p.ExitCode
}

$software = @("--backend", "dx12", "--software")
$code = Watch-Viewer (@("--library", "library", "--import", "qzwfolder/data", "--flow", "out/flow",
  "--flow-part", $part, "--flow-limit", "1200") + $software) out/output 22
Get-Content out/output.txt, out/output.err.txt -Tail 15
echo "flow: exit code $code"
if ($code -ne 0) { throw "the flow failed, so it does not show enough" }
if ($part -eq "base") {
  # Things that go wrong: a folder that is not there, a library that is damaged or a file.
  $null = New-Item -ItemType Directory qzwfolder/damaged -Force
  Copy-Item (Get-ChildItem qzwfolder/data -Recurse -Filter *.dcm)[0] qzwfolder/file
  Copy-Item library/* qzwfolder/damaged -Recurse
  foreach ($f in Get-ChildItem qzwfolder/damaged -Filter *.sqlite*) {
    $bytes = [IO.File]::ReadAllBytes($f.FullName)
    for ($i = 4096; $i -lt $bytes.Length; $i += 97) { $bytes[$i] = 255 }
    [IO.File]::WriteAllBytes($f.FullName, $bytes)
  }
  # The database is a folder, so it cannot be opened.
  $null = New-Item -ItemType Directory qzwfolder/closed/library.sqlite -Force
  $n = 0
  foreach ($a in @("--library", "qzwfolder/new", "--import", "qzwfolder/missing"),
                 @("--library", "qzwfolder/file", "--import", "qzwfolder/data"),
                 @("--library", "qzwfolder/damaged", "--import", "qzwfolder/data"),
                 @("--library", "qzwfolder/closed", "--import", "qzwfolder/data")) {
    $n++
    $null = New-Item -ItemType Directory "out/wrong-$n" -Force
    $code = Watch-Viewer ($a + @("--flow", "out/wrong-$n", "--flow-limit", "60") + $software) "out/wrong-$n-output" 4
    echo "wrong ${n}: exit code $code"
    Get-Content "out/wrong-$n-output.txt", "out/wrong-$n-output.err.txt" -Tail 4
  }
}
$titles.Keys | Sort-Object | Tee-Object out/titles.txt
if ($titles.Count -eq 0) { throw "no window title was seen" }
# Windows notes a crash with its message here.
Get-WinEvent -FilterHashtable @{ LogName = "Application"; StartTime = (Get-Item start.txt).LastWriteTime } `
  -ErrorAction SilentlyContinue | Format-List ProviderName, Message | Out-File -Encoding utf8 out/events.txt
$places = @("out", $env:TEMP, $env:LOCALAPPDATA, $env:APPDATA, "$env:ProgramData\Microsoft\Windows\WER")
python fuzz/privacy/check.py search start.txt --library library --exempt qzwfolder @places
if ($LASTEXITCODE -ne 0) { throw "patient data was found, or the search is worth nothing" }

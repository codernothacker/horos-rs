# A call of the graphics driver never returns: the program has to say so, end, and start itself
# again.
#   stuck.ps1 PROGRAM [options of the program]
$ErrorActionPreference = "Stop"
$program, $options = $args
$work = Join-Path ([IO.Path]::GetTempPath()) "viewer-stuck-$PID"
New-Item -ItemType Directory $work | Out-Null
$log = Join-Path $work "log.txt"
$options = @($options) + @("--library", (Join-Path $work "library"), "--gpu-stuck")
$first = Start-Process $program $options -PassThru -RedirectStandardError $log
$null = $first.Handle
$second = $null
try {
    if (!$first.WaitForExit(60000)) { throw "the program did not end" }
    # Its own exit code, not that of a panic.
    if ($first.ExitCode -ne 1) { throw "exit code $($first.ExitCode)" }
    $second = Get-CimInstance Win32_Process -Filter "ParentProcessId = $($first.Id)" |
        Where-Object { $_.CommandLine -like "*--restarted*" }
    if (!$second) { throw "it was not started again" }
    if ($second.CommandLine -like "*--gpu-stuck*") { throw "the new one has the option too" }
    # It has the library and goes on.
    Start-Sleep 20
    if (!(Get-Process -Id $second.ProcessId -ErrorAction SilentlyContinue)) {
        throw "the new one ended"
    }
    "the program ended and started again"
} finally {
    if (Test-Path $log) { Get-Content $log }
    foreach ($id in @($first.Id) + @($second.ProcessId)) {
        if ($id) { Stop-Process -Id $id -Force -ErrorAction SilentlyContinue }
    }
}
if (!(Select-String -Quiet "does not answer any more" $log)) { throw "nothing in the log" }

# Used by .github/workflows/app-flow.yml for the part "output": two DICOM printers that are made
# for the tests. They can only be reached from this computer, and print nothing.
cargo build --release -p viewer-dicom-print --example test_printer
if ($LASTEXITCODE -ne 0) { throw "no test printer" }
New-Item -ItemType Directory -Force out/films | Out-Null
$printers = Start-Process "$PWD/target/release/examples/test_printer.exe" `
  -ArgumentList "21114", "21115", "out/films" -PassThru -NoNewWindow `
  -RedirectStandardOutput out/printers.txt -RedirectStandardError out/printers.err.txt
$until = (Get-Date).AddSeconds(30)
while (-not (Select-String -Quiet "ready" out/printers.txt)) {
  if ($printers.HasExited -or (Get-Date) -gt $until) { Get-Content out/printers.err.txt; throw "no test printer" }
  Start-Sleep -Milliseconds 300
}
# For flow/output.rs.
$env:VIEWER_FLOW_PRINTER_PORT = "21114"
$env:VIEWER_FLOW_FULL_PRINTER_PORT = "21115"

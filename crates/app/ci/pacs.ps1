# Used by .github/workflows/app-flow.yml for the part "pacs": a DICOM archive of DCMTK with
# made-up images. It can only be reached from this computer.
. crates/app/ci/windows.ps1
$version = "dcmtk-3.6.9-win64-dynamic"
$sum = "5BA7C6446727356C0C71C806357CEA4B773265A3AB7637EBAA5F7FC922E69E00"
Invoke-WebRequest "https://dicom.offis.de/download/dcmtk/dcmtk369/bin/$version.zip" -OutFile dcmtk.zip
if ((Get-FileHash dcmtk.zip -Algorithm SHA256).Hash -ne $sum) { throw "this is not the DCMTK that was checked" }
Expand-Archive dcmtk.zip dcmtk
$dcmtk = "$PWD\dcmtk\$version"
$env:DCMDICTPATH = "$dcmtk\share\dcmtk-3.6.9\dicom.dic"
# These listen on all addresses. The rules do not concern connections from here.
foreach ($name in "dcmqrscp", "movescu") {
  New-NetFirewallRule -DisplayName "$name of the tests" -Direction Inbound -Action Block `
    -Program "$dcmtk\bin\$name.exe" | Out-Null
}

New-Item -ItemType Directory -Force area, out | Out-Null
@"
NetworkTCPPort = 21112
MaxPDUSize = 16384
MaxAssociations = 8
HostTable BEGIN
viewer = (VIEWER, 127.0.0.1, 21113)
HostTable END
VendorTable BEGIN
VendorTable END
AETable BEGIN
ARCHIVE $PWD\area RW (50, 1024mb) ANY
AETable END
"@ | Set-Content -Encoding ascii dcmqrscp.cfg
$archive = Start-Process "$dcmtk\bin\dcmqrscp.exe" -ArgumentList "-v", "-dhl", "-c", "dcmqrscp.cfg" `
  -PassThru -NoNewWindow -RedirectStandardOutput out/dcmqrscp.txt -RedirectStandardError out/dcmqrscp.err.txt
$answers = $false
for ($i = 0; $i -lt 20 -and -not $answers; $i++) {
  Start-Sleep -Milliseconds 500
  if ($archive.HasExited) { Get-Content out/dcmqrscp.txt, out/dcmqrscp.err.txt; throw "dcmqrscp has ended" }
  & "$dcmtk\bin\echoscu.exe" -aec ARCHIVE 127.0.0.1 21112
  $answers = $LASTEXITCODE -eq 0
}
if (-not $answers) { throw "dcmqrscp does not answer" }
& "$dcmtk\bin\storescu.exe" -v -aec ARCHIVE +sd 127.0.0.1 21112 data-archive *> out/storescu.txt
if ($LASTEXITCODE -ne 0) { Get-Content out/storescu.txt; throw "storescu failed" }
# For flow/pacs.rs.
$env:VIEWER_FLOW_ARCHIVE_PORT = "21112"
$env:VIEWER_FLOW_LISTENER_PORT = "21113"
$env:VIEWER_FLOW_ARCHIVE_AREA = "$PWD\area"
$env:VIEWER_FLOW_ARCHIVE_DATA = "$PWD\data-archive"
# For flow/serve.rs.
$env:VIEWER_FLOW_DCMTK = "$dcmtk\bin"

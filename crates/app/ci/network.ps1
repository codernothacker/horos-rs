# Used by .github/workflows/app-flow.yml for the part "network", after pacs.ps1: a browser and
# another program for the web server, and a made-up mail program.
python -m pip install --quiet playwright==1.55.0 dicomweb-client==0.60.1 pydicom==3.0.1 numpy==2.3.3
if ($LASTEXITCODE -ne 0) { throw "the programs for the web server cannot be installed" }
$env:VIEWER_FLOW_WEB = "$PWD\crates\app\ci\web.py"

# Without it Windows says that there is no mail program, as nobody has set one up here.
rustc --edition 2024 -O --crate-type cdylib -o mailprobe.dll crates/app/ci/mailprobe.rs
if ($LASTEXITCODE -ne 0) { throw "the made-up mail program was not built" }
foreach ($root in "HKCU:", "HKLM:") {
  $key = "$root\Software\Clients\Mail"
  New-Item -Force "$key\Mail of the tests" | Out-Null
  Set-Item $key "Mail of the tests"
  Set-Item "$key\Mail of the tests" "Mail of the tests"
  Set-ItemProperty "$key\Mail of the tests" DLLPath "$PWD\mailprobe.dll"
}
$env:VIEWER_FLOW_MAIL = "$PWD\out\mail.txt"

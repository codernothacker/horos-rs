# Used by .github/workflows/app-flow.yml for the part "serve", after pacs.ps1: a browser that
# brings files to the web server.
python -m pip install --quiet playwright==1.55.0 pydicom==3.0.1
if ($LASTEXITCODE -ne 0) { throw "the programs for the web server cannot be installed" }
$env:VIEWER_FLOW_UPLOAD = "$PWD\crates\app\ci\upload.py"

# Used by .github/workflows/app-flow.yml.
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Windows.Forms, System.Drawing

function Save-Screen($path) {
  $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $i = New-Object System.Drawing.Bitmap $b.Width, $b.Height
  $g = [System.Drawing.Graphics]::FromImage($i)
  $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
  $g.Dispose()
  $i.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
  $i.Dispose()
}

# Output goes to $log.txt and $log.err.txt.
function Start-Viewer($arguments, $log) {
  $p = Start-Process target/release/viewer-app.exe -ArgumentList $arguments -PassThru -NoNewWindow `
    -RedirectStandardOutput "$log.txt" -RedirectStandardError "$log.err.txt"
  # Without this the exit code is lost.
  $null = $p.Handle
  $p
}

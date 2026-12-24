# Used by .github/workflows/app-flow.yml for the part "print": the printer of Windows that makes
# PDF files. The flow gives it the name of the file, so that it shows no dialog.
Start-Service Spooler
$name = "Microsoft Print to PDF"
if (-not (Get-Printer -Name $name -ErrorAction SilentlyContinue)) {
  Enable-WindowsOptionalFeature -Online -NoRestart -FeatureName Printing-PrintToPDFServices-Features | Out-Null
}
if (-not (Get-Printer -Name $name -ErrorAction SilentlyContinue)) {
  Add-PrinterDriver -Name $name
  Add-Printer -Name $name -DriverName $name -PortName "PORTPROMPT:"
}
Get-Printer | Format-Table Name, DriverName, PortName
Get-Printer -Name $name | Out-Null

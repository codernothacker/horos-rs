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

# A printer that puts four pages on a sheet, to be asked about it. Nothing is printed there.
$driver = "Microsoft PS Class Driver"
$four = "Four on a sheet"
Add-PrinterDriver -Name $driver
if (-not (Get-PrinterPort -Name "NUL:" -ErrorAction SilentlyContinue)) { Add-PrinterPort -Name "NUL:" }
if (-not (Get-Printer -Name $four -ErrorAction SilentlyContinue)) {
  Add-Printer -Name $four -DriverName $driver -PortName "NUL:"
}
$ticket = [xml](Get-PrintConfiguration -PrinterName $four).PrintTicketXML
$value = $ticket.SelectSingleNode("//*[@name='psk:PagesPerSheet']/*[local-name()='Value']")
if ($value) {
  $value.InnerText = "4"
  Set-PrintConfiguration -PrinterName $four -PrintTicketXml $ticket.OuterXml
} else {
  # The driver says nothing about it as long as it is one page.
  Write-Host $ticket.OuterXml
  $capabilities = [xml](Get-PrintConfiguration -PrinterName $four).PrintCapabilitiesXML
  $features = $capabilities.SelectNodes("//*[local-name()='Feature']") | ForEach-Object { $_.name }
  Write-Host "features: $features"
}
$ticket = (Get-PrintConfiguration -PrinterName $four).PrintTicketXML
Write-Host ([regex]::Match($ticket, "PagesPerSheet.{0,120}").Value)

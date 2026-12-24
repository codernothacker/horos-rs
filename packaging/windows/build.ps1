# Makes the installer from a release build of the program:
#   packaging/windows/build.ps1 -Arch x64
# Needs PowerShell 7, cargo and the C++ build tools, which the program needs too.
param(
  [Parameter(Mandatory)][ValidateSet("x64", "arm64")][string]$Arch,
  [string]$Exe = "target/release/viewer-app.exe",
  [string]$Version,
  [string]$Out = "target/installer"
)
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true
$root = Resolve-Path "$PSScriptRoot/../.."
$tools = "$root/target/installer-tools"
$product = Get-Content "$PSScriptRoot/product.json" -Raw | ConvertFrom-Json

# Downloads once and accepts only the file with this SHA-256.
function Get-Tool($name, $url, $sha256) {
  $file = "$tools/$name"
  if (-not (Test-Path $file)) {
    New-Item -ItemType Directory -Force $tools | Out-Null
    Invoke-WebRequest $url -OutFile "$file.part" -MaximumRetryCount 5 -RetryIntervalSec 5
    Move-Item "$file.part" $file
  }
  if ((Get-FileHash $file -Algorithm SHA256).Hash -ne $sha256) {
    Remove-Item $file
    throw "$name does not have the expected checksum"
  }
  $file
}

function Get-Inno {
  $setup = Get-Tool "innosetup.exe" `
    "https://github.com/jrsoftware/issrc/releases/download/is-6_7_4/innosetup-6.7.4.exe" `
    "a549929319f9120716677c685535ca4671e4b937b5fdc87e2585f32d8eb30e8c"
  $folder = "$tools/inno-6.7.4"
  if (-not (Test-Path "$folder/ISCC.exe")) {
    $a = "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CURRENTUSER", "/PORTABLE=1", "/DIR=`"$($folder -replace '/', '\')`""
    $p = Start-Process $setup $a -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "Inno Setup ended with $($p.ExitCode)" }
  }
  "$folder/ISCC.exe"
}

function Get-CargoAbout {
  # The one for x64 where this PowerShell runs as x64.
  $native = [System.Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture -eq "Arm64"
  $triple = $native ? "aarch64-pc-windows-msvc" : "x86_64-pc-windows-msvc"
  $sha256 = $native ? "f05a79c38eeffa45098091f6325682ef0801a1078b4e706e024585fa2bfb641b" `
    : "9e2942533ef1c592c4a70bdb384cae1550a3f5fc9ae40379b6662e3d2f16fe02"
  $name = "cargo-about-0.9.3-$triple"
  $archive = Get-Tool "$name.tar.gz" `
    "https://github.com/EmbarkStudios/cargo-about/releases/download/0.9.3/$name.tar.gz" $sha256
  # Not the tar of Git, which takes C: for the name of a computer.
  & "$env:SystemRoot/System32/tar.exe" -xzf $archive -C $tools
  "$tools/$name/cargo-about.exe"
}

# The program must start on a Windows where nothing else is installed.
function Test-Program($path) {
  $vswhere = "${env:ProgramFiles(x86)}/Microsoft Visual Studio/Installer/vswhere.exe"
  $dumpbin = & $vswhere -latest -products * -find "VC/Tools/MSVC/**/bin/Host*/*/dumpbin.exe" | Select-Object -First 1
  if (-not $dumpbin) { throw "dumpbin.exe is missing" }
  $machine = @{ x64 = "8664"; arm64 = "AA64" }[$Arch]
  if (-not (& $dumpbin /nologo /headers $path | Select-String "^\s+$machine machine")) {
    throw "$path is not a program for $Arch"
  }
  $dlls = & $dumpbin /nologo /dependents $path |
    ForEach-Object { if ($_ -match "^\s+(\S+\.dll)\s*$") { $Matches[1] } } | Sort-Object -Unique
  if (-not $dlls) { throw "dumpbin lists no DLL" }
  foreach ($dll in $dlls) {
    if ($dll -match "^(api|ext)-ms-win-") { continue }
    # Build machines have the C++ runtime in the system folder; a new Windows has not.
    $file = "$env:SystemRoot/System32/$dll"
    if ($dll -match "^(vcruntime|msvcp|concrt|vcomp|vccorlib|ucrtbased)" -or -not (Test-Path $file)) {
      throw "$dll is not a part of Windows"
    }
  }
  Write-Host "DLLs, all from Windows: $($dlls -join ', ')"
}

function Write-Licences($folder, $metadata) {
  New-Item -ItemType Directory -Force $folder | Out-Null
  Copy-Item "$root/COPYING.LESSER" "$folder/LGPL-3.0.txt"
  Copy-Item "$PSScriptRoot/GPL-3.0.txt" $folder

  $own = foreach ($file in Get-ChildItem "$root/crates/*/NOTICE") { Get-Content $file -Raw }
  $own -join "`n" | Set-Content "$folder/NOTICE.txt"

  # The licence asks for the source code of exactly this program.
  $commit = git -C $root rev-parse HEAD
  $changed = git -C $root status --porcelain --untracked-files=no
  $source = @("$($product.name) is free software under the GNU Lesser General Public License, version 3.",
    "Not for diagnostic use.", "", "The complete source code of this program, and how it is built:",
    "$($product.source)/tree/$commit", "",
    "The Rust libraries and their versions are in its file Cargo.lock.")
  if ($changed) { $source += "", "This build has changes that are not there. Do not pass it on." }
  $source | Set-Content "$folder/SOURCE.txt"

  # Rust's own library is a part of the program as well.
  Copy-Item "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" "$folder/Rust-library.html"

  $crates = "$tools/crates.txt"
  & (Get-CargoAbout) generate --fail --frozen -m "$root/crates/app/Cargo.toml" `
    -c "$PSScriptRoot/about.toml" -o $crates "$PSScriptRoot/about.hbs"
  $text = @("Licences of the libraries in this program", "", "First libraries in C and C++ and fonts, then the Rust libraries by licence.", "")
  # What cargo-about does not see: code of others inside of Rust packages.
  $bundled = @(
    @("libjpeg-turbo", "turbojpeg-sys", @("libjpeg-turbo/LICENSE.md", "libjpeg-turbo/README.ijg")),
    @("CharLS", "charls-sys", @("charls/LICENSE.md")),
    @("OpenJPEG (translated to Rust)", "openjp2", @("LICENSE")),
    @("SQLite", "libsqlite3-sys", @()),
    @("AWS-LC", "aws-lc-sys", @("aws-lc/LICENSE", "aws-lc/third_party/fiat/LICENSE")),
    @("Fonts", "epaint_default_fonts", @("fonts/OFL.txt", "fonts/UFL.txt", "fonts/Hack-Regular.txt", "fonts/emoji-icon-font-mit-license.txt")),
    @("Instrument Sans (font)", "viewer-app", @("assets/InstrumentSans-OFL.txt"))
  )
  foreach ($entry in $bundled) {
    $name, $crate, $files = $entry
    $package = @($metadata.packages | Where-Object name -eq $crate)
    if ($package.Count -ne 1) { throw "$($package.Count) versions of $crate; see build.ps1" }
    $text += ("=" * 80), "$name (in $crate $($package[0].version))", ("-" * 80)
    if ($name -eq "libjpeg-turbo") {
      $text += "This software is based in part on the work of the Independent JPEG Group.", ""
    }
    if ($name -eq "SQLite") { $text += "SQLite is in the public domain. See https://sqlite.org/copyright.html", "" }
    foreach ($file in $files) {
      $text += (Get-Content (Join-Path (Split-Path $package[0].manifest_path) $file) -Raw), ""
    }
  }
  $text + (Get-Content $crates -Raw) | Set-Content "$folder/Libraries.txt"
}

$metadata = cargo metadata --format-version 1 --locked | ConvertFrom-Json -AsHashtable
$metadata = [pscustomobject]@{ packages = $metadata.packages | ForEach-Object { [pscustomobject]$_ } }
if (-not $Version) { $Version = ($metadata.packages | Where-Object name -eq "viewer-app").version }

Test-Program $Exe
$stage = "$root/target/installer-stage"
if (Test-Path $stage) { Remove-Item -Recurse $stage }
New-Item -ItemType Directory $stage | Out-Null
Copy-Item $Exe "$stage/$($product.exe)"
Write-Licences "$stage/Licences" $metadata

New-Item -ItemType Directory -Force $Out | Out-Null
$name = "$($product.setup)-$Version-$Arch"
& (Get-Inno) /Qp "/DAppGuid=$($product.app_guid)" "/DAppName=$($product.name)" `
  "/DAppPublisher=$($product.publisher)" "/DAppExe=$($product.exe)" "/DProgId=$($product.prog_id)" "/DAppSource=$($product.source)" `
  "/DAppVersion=$Version" "/DArch=$Arch" "/DStage=$stage" "/DOutputDir=$(Resolve-Path $Out)" `
  "/DOutputName=$name" "$PSScriptRoot/viewer.iss"
$file = Get-Item "$Out/$name.exe"
$hash = (Get-FileHash $file -Algorithm SHA256).Hash.ToLower()
"$hash  $($file.Name)" | Set-Content "$($file.FullName).sha256"
Write-Host "$($file.Name): $($file.Length) bytes, SHA-256 $hash"

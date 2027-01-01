# Builds the edgetoss.exe to release, without this computer's folder names inside.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$home1 = $env:USERPROFILE.Replace('\', '\\')
cargo build --release --bin edgetoss --config "build.rustflags=['--remap-path-prefix=$home1=~']"
if ($LASTEXITCODE) { exit $LASTEXITCODE }
Copy-Item target\release\edgetoss.exe edgetoss.exe -Force
Get-Item edgetoss.exe | Select-Object Name, Length

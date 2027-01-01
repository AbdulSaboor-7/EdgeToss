# Builds the toss.exe to release, without this computer's folder names inside.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$home1 = $env:USERPROFILE.Replace('\', '\\')
cargo build --release --bin toss --config "build.rustflags=['--remap-path-prefix=$home1=~']"
if ($LASTEXITCODE) { exit $LASTEXITCODE }
Copy-Item target\release\toss.exe toss.exe -Force
Get-Item toss.exe | Select-Object Name, Length

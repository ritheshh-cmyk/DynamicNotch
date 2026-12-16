param(
    [string]$Executable = "target/release/dynamic-notch.exe",
    [string]$Architecture = "x64"
)
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
$exe = (Resolve-Path $Executable).Path
$destination = Join-Path "dist" "DynamicNotch-windows-$Architecture"
New-Item -ItemType Directory -Force $destination | Out-Null
Copy-Item $exe (Join-Path $destination "dynamic-notch.exe") -Force
Copy-Item "$root/LICENSE","$root/README.md","$root/CHANGELOG.md","$root/.env.example" -Destination $destination -Force
Compress-Archive -Path $destination -DestinationPath "$destination.zip" -Force
Get-FileHash "$destination.zip" -Algorithm SHA256

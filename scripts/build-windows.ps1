$ErrorActionPreference = "Stop"

$RootDir = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
Set-Location $RootDir

Write-Host "Building release binary for Windows..."
cargo build --release

$DistDir = Join-Path $RootDir "dist"
New-Item -ItemType Directory -Force -Path $DistDir | Out-Null

$OutExe = Join-Path $DistDir "token-quota-bar.exe"
Copy-Item -Force (Join-Path $RootDir "target\release\token-quota-bar.exe") $OutExe

Write-Host "Done: $OutExe"

# Build Funnel for Windows (x64) on Windows and zip it, like build-macos.sh.
#
#   powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1
#   → dist\Funnel-<version>-windows-x64.zip
#
# Needs Rust (rustup.rs) and the Visual Studio Build Tools
# ("Desktop development with C++"). Used by CI as well.
$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' |
    Select-Object -First 1).Matches[0].Groups[1].Value
$stage = "dist\windows\Funnel"
$zip = "dist\Funnel-$version-windows-x64.zip"

Write-Host "> Funnel $version - Windows x64"
cargo build --release -p funnel-desktop
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "> Packaging $zip"
Remove-Item -Recurse -Force "dist\windows" -ErrorAction SilentlyContinue
Remove-Item -Force $zip -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item "target\release\funnel.exe" "$stage\Funnel.exe"
# Same text with the version filled in; WriteAllText keeps the CRLF line endings.
$readme = (Get-Content -Raw "packaging\windows\README.txt").Replace("{{VERSION}}", $version)
[System.IO.File]::WriteAllText("$PWD\$stage\Read me first.txt", $readme)
Compress-Archive -Path $stage -DestinationPath $zip

$size = [math]::Round((Get-Item $zip).Length / 1MB, 1)
Write-Host ""
Write-Host "OK $zip ($size MB) - unzip and run Funnel.exe"

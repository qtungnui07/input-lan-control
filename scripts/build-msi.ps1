<#
.SYNOPSIS
  Build ShareDesk in release mode and package it as an MSI with WiX v5.

.DESCRIPTION
  Output: dist\ShareDesk-<version>-x64.msi and dist\ShareDesk-<version>-x64.msi.sha256
  The version comes from [workspace.package] in Cargo.toml.

.PARAMETER Version
  Override the version (used by CI tests that build two versions to check upgrades).

.PARAMETER SkipCargo
  Reuse an existing target\release\ShareDesk.exe.
#>
param(
    [string]$Version = "",
    [switch]$SkipCargo
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

if (-not $Version) {
    $toml = Get-Content (Join-Path $root "Cargo.toml") -Raw
    if ($toml -notmatch '(?ms)\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
        throw "Cannot find [workspace.package] version in Cargo.toml"
    }
    $Version = $Matches[1]
}
# MSI versions are major.minor.build (numbers only).
$msiVersion = ($Version -split '[-+]')[0]
Write-Host "ShareDesk $Version (MSI $msiVersion)"

if (-not $SkipCargo) {
    cargo build --release -p sharedesk-app
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}
$binDir = Join-Path $root "target\release"
if (-not (Test-Path (Join-Path $binDir "ShareDesk.exe"))) { throw "target\release\ShareDesk.exe not found" }

dotnet tool restore | Out-Null
if ($LASTEXITCODE -ne 0) { throw "dotnet tool restore failed" }
foreach ($ext in @("WixToolset.Firewall.wixext/5.0.2", "WixToolset.Util.wixext/5.0.2")) {
    dotnet wix extension add -g $ext | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "wix extension add $ext failed" }
}

$dist = Join-Path $root "dist"
New-Item -ItemType Directory -Force $dist | Out-Null
$name = "ShareDesk-$Version-x64.msi"
$msi = Join-Path $dist $name

Push-Location (Join-Path $root "installer")
try {
    dotnet wix build ShareDesk.wxs `
        -arch x64 `
        -ext WixToolset.Firewall.wixext `
        -ext WixToolset.Util.wixext `
        -d "Version=$msiVersion" `
        -d "BinDir=$binDir" `
        -o $msi
    if ($LASTEXITCODE -ne 0) { throw "wix build failed" }
} finally {
    Pop-Location
}

$hash = (Get-FileHash -Algorithm SHA256 $msi).Hash.ToLower()
# Plain ASCII "<hash>  <file>" (sha256sum format), read by the updater.
[System.IO.File]::WriteAllText("$msi.sha256", "$hash  $name`n")
Get-ChildItem $dist -Filter "ShareDesk-$Version-x64.msi*" | Format-Table Name, Length
Write-Host "SHA-256: $hash"

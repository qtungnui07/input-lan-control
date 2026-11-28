<#
.SYNOPSIS
  Install → upgrade → downgrade-blocked → uninstall test for the ShareDesk MSI.

.DESCRIPTION
  Needs an elevated shell (it really installs software). Used by CI on a
  throwaway Windows runner; you can run it on a test machine too.

  1. Build MSIs for two versions (same binaries, different ProductVersion).
  2. Install the old one, write a user config file.
  3. Install the new one over it.
  4. Check: exactly one "ShareDesk" entry in Apps & features, with the new
     version; the exe is in Program Files; the firewall rule exists; the user
     config is untouched.
  5. Installing the old version again must fail (downgrade blocked).
  6. Uninstall; the entry, exe and firewall rule are gone, config is kept.
#>
param(
    [string]$OldVersion = "0.1.0",
    [string]$NewVersion = "0.1.1"
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$build = Join-Path $PSScriptRoot "build-msi.ps1"

$principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw "Run this script from an elevated (administrator) shell."
}

function Fail($msg) { Write-Host "FAIL: $msg" -ForegroundColor Red; exit 1 }
function Pass($msg) { Write-Host "ok   $msg" -ForegroundColor Green }

function Get-Entries {
    $keys = @(
        "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*",
        "HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*"
    )
    @(Get-ItemProperty $keys -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -eq "ShareDesk" })
}

function Invoke-Msi([string[]]$msiArgs) {
    $log = Join-Path $env:TEMP ("sharedesk-msi-" + [guid]::NewGuid() + ".log")
    $p = Start-Process msiexec.exe -ArgumentList ($msiArgs + @("/qn", "/norestart", "/l*v", "`"$log`"")) -Wait -PassThru
    return @{ Code = $p.ExitCode; Log = $log }
}

& $build -Version $OldVersion
& $build -Version $NewVersion -SkipCargo
$oldMsi = Join-Path $root "dist\ShareDesk-$OldVersion-x64.msi"
$newMsi = Join-Path $root "dist\ShareDesk-$NewVersion-x64.msi"
$exe = Join-Path $env:ProgramFiles "ShareDesk\ShareDesk.exe"

# --- install old ------------------------------------------------------------
$r = Invoke-Msi @("/i", "`"$oldMsi`"")
if ($r.Code -ne 0) { Get-Content $r.Log -Tail 40; Fail "install $OldVersion exit $($r.Code)" }
$e = Get-Entries
if ($e.Count -ne 1 -or $e[0].DisplayVersion -ne $OldVersion) { Fail "expected one entry $OldVersion, got $($e | ForEach-Object DisplayVersion)" }
if (-not (Test-Path $exe)) { Fail "exe missing after install" }
Pass "installed $OldVersion"

# User settings written by the app (simulated).
$cfgDir = Join-Path $env:APPDATA "ShareDesk"
New-Item -ItemType Directory -Force $cfgDir | Out-Null
$cfg = Join-Path $cfgDir "config.toml"
$marker = "device_name = `"UPGRADE-TEST-$([guid]::NewGuid())`"`n"
[System.IO.File]::WriteAllText($cfg, $marker)

# --- upgrade ----------------------------------------------------------------
$r = Invoke-Msi @("/i", "`"$newMsi`"")
if ($r.Code -ne 0) { Get-Content $r.Log -Tail 40; Fail "upgrade to $NewVersion exit $($r.Code)" }
$e = Get-Entries
if ($e.Count -ne 1) { Fail "expected exactly one Apps & features entry after upgrade, found $($e.Count)" }
if ($e[0].DisplayVersion -ne $NewVersion) { Fail "entry shows $($e[0].DisplayVersion), expected $NewVersion" }
if (-not (Test-Path $exe)) { Fail "exe missing after upgrade" }
if ([System.IO.File]::ReadAllText($cfg) -ne $marker) { Fail "user config changed by upgrade" }
$rule = Get-NetFirewallApplicationFilter -Program $exe -ErrorAction SilentlyContinue
if (-not $rule) { Fail "firewall rule for ShareDesk.exe not found" }
Pass "upgraded to $NewVersion (one entry, config kept, firewall rule present)"

# --- downgrade must be blocked ---------------------------------------------
$r = Invoke-Msi @("/i", "`"$oldMsi`"")
if ($r.Code -eq 0) { Fail "downgrade to $OldVersion was allowed" }
$e = Get-Entries
if ($e.Count -ne 1 -or $e[0].DisplayVersion -ne $NewVersion) { Fail "downgrade attempt changed the installation" }
Pass "downgrade blocked (exit $($r.Code))"

# --- uninstall --------------------------------------------------------------
$r = Invoke-Msi @("/x", "`"$newMsi`"")
if ($r.Code -ne 0) { Get-Content $r.Log -Tail 40; Fail "uninstall exit $($r.Code)" }
if ((Get-Entries).Count -ne 0) { Fail "entry still present after uninstall" }
if (Test-Path $exe) { Fail "exe still present after uninstall" }
if (Get-NetFirewallApplicationFilter -Program $exe -ErrorAction SilentlyContinue) { Fail "firewall rule left behind" }
if (-not (Test-Path $cfg)) { Fail "uninstall deleted user settings" }
Pass "uninstalled cleanly (settings kept)"

Remove-Item $cfg -Force
Write-Host "All installer checks passed." -ForegroundColor Green

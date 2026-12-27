# ---------------------------------------------------------------------------------------------
# Copyright (c) 2026 Sudosy Labs. All rights reserved.
# Licensed under the GNU Affero General Public License, version 3 only.
# See LICENSE in the project root for license information.
# SPDX-License-Identifier: AGPL-3.0-only
# ---------------------------------------------------------------------------------------------

# Install, upgrade and remove a setup program silently, and check what each step leaves:
# build\check-windows-installer.ps1 <setup program> <channel>. It uses this account's own
# registry and Start menu, so it stops if the channel is already installed.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Setup,
    [Parameter(Mandatory)][ValidateSet('stable', 'pre', 'dev')][string]$Channel,
    [string]$Folder = (Join-Path ([IO.Path]::GetTempPath()) "skywalk-setup-$Channel")
)
$ErrorActionPreference = 'Stop'
$stem = @{ stable = 'skywalk'; pre = 'skywalk-pre'; dev = 'skywalk-dev' }[$Channel]
$name = @{ stable = 'Skywalk'; pre = 'Skywalk Pre-release'; dev = 'Skywalk Dev' }[$Channel]
$id = @{ stable = 'fr.sudosy.skywalk'; pre = 'fr.sudosy.skywalk.pre'; dev = 'fr.sudosy.skywalk.dev' }[$Channel]
$listed = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$id"
$type = "HKCU:\Software\Classes\$id.invitation"
$openWith = 'HKCU:\Software\Classes\.skywalk\OpenWithProgids'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) "$name.lnk"
$program = Join-Path $Folder "$stem.exe"

function Assert([bool]$holds, [string]$what) {
    if (!$holds) { throw "Failed: $what" }
    Write-Output "ok: $what"
}
function Invoke-Setup {
    # NSIS reads the rest of the line after /D= as the folder, so it is last and unquoted.
    (Start-Process $Setup -ArgumentList "/S /D=$Folder" -PassThru -Wait).ExitCode
}
function Test-Value([string]$key, [string]$value) {
    (Test-Path $key) -and ((Get-Item $key).Property -contains $value)
}

if ((Test-Path $listed) -or (Test-Path $Folder)) { throw "$name or $Folder is already here." }
$version = (Get-Item $Setup).VersionInfo
Assert ($version.ProductName -eq $name) 'setup names the application'

Assert ((Invoke-Setup) -eq 0) 'setup installs'
Assert (Test-Path $program) 'the program is installed'
Assert (Test-Path "$Folder\licenses\skywalk.txt") 'its licenses are installed'
Assert (Test-Path "$Folder\relink\source\Cargo.toml") 'its relink source is installed'
Assert (Test-Path $shortcut) 'the Start menu has it'
Assert ((Get-ItemProperty $listed).DisplayVersion -eq $version.ProductVersion) 'Windows lists its version'
Assert ((Get-ItemProperty "$type\shell\open\command").'(default)' -eq "`"$program`" `"%1`"") 'it opens invitations'
Assert (Test-Value $openWith "$id.invitation") 'Open With offers it'

# Something of the person's in the folder, and the application's own sign-in setting.
Set-Content "$Folder\theirs.txt" 'not from setup'
if (!(Test-Path $run)) { New-Item $run | Out-Null }
Set-ItemProperty $run $name "`"$program`" --signed-in"

$open = [IO.File]::Open($program, 'Open', 'Read', 'Read')
try { Assert ((Invoke-Setup) -eq 2) 'setup refuses while the application is open' } finally { $open.Close() }
Assert (Test-Path $program) 'a refused upgrade leaves the application'
Assert ((Invoke-Setup) -eq 0) 'setup upgrades'

# The uninstaller goes on in a copy of itself after this process ends.
Start-Process "$Folder\Uninstall.exe" -ArgumentList '/S' -Wait
$deadline = (Get-Date).AddSeconds(30)
while ((Test-Path $listed) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 200 }
Assert (!(Test-Path $listed)) 'Windows no longer lists it'
Assert (!(Test-Path $shortcut)) 'the Start menu no longer has it'
Assert (!(Test-Path $type)) 'its file type is gone'
Assert (!(Test-Value $openWith "$id.invitation")) 'Open With no longer offers it'
Assert (!(Test-Value $run $name)) 'it no longer starts at sign-in'
$left = @(Get-ChildItem $Folder | ForEach-Object Name)
Assert (($left -join ',') -eq 'theirs.txt') "only the person's own file is left"
Remove-Item "$Folder\theirs.txt"
Remove-Item $Folder

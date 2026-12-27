# ---------------------------------------------------------------------------------------------
# Copyright (c) 2026 Sudosy Labs. All rights reserved.
# Licensed under the GNU Affero General Public License, version 3 only.
# See LICENSE in the project root for license information.
# SPDX-License-Identifier: AGPL-3.0-only
# ---------------------------------------------------------------------------------------------

# Register only this unpacked build in Open With. Leave the user's default intact.
[CmdletBinding()]
param([switch]$Unregister)
$ErrorActionPreference = 'Stop'
$classes = 'HKCU:\Software\Classes'
$progId = '{identifier}.invitation'
$path = Join-Path $classes $progId
$list = Join-Path $classes '.skywalk\OpenWithProgids'
$exe = Join-Path $PSScriptRoot '{filename}'
if ($Unregister) {
    if (Test-Path $list) {
        Remove-ItemProperty -LiteralPath $list -Name $progId -ErrorAction SilentlyContinue
    }
    if (Test-Path $path) {
        Remove-Item -LiteralPath $path -Recurse
    }
    return
}
if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw "Missing $exe" }
New-Item -Path "$path\shell\open\command" -Force | Out-Null
Set-Item -LiteralPath $path -Value '{name} invitation'
Set-Item -LiteralPath "$path\shell\open\command" -Value ('"{0}" "%1"' -f $exe)
New-Item -Path "$path\DefaultIcon" -Force | Out-Null
Set-Item -LiteralPath "$path\DefaultIcon" -Value ('"{0}",0' -f $exe)
if (!(Test-Path $list)) { New-Item -Path $list -Force | Out-Null }
New-ItemProperty -LiteralPath $list -Name $progId -PropertyType String -Value '' -Force | Out-Null

# ---------------------------------------------------------------------------------------------
# Copyright (c) 2026 Sudosy Labs. All rights reserved.
# Licensed under the GNU Affero General Public License, version 3 only.
# See LICENSE in the project root for license information.
# SPDX-License-Identifier: AGPL-3.0-only
# ---------------------------------------------------------------------------------------------

# Run on a signed-in desktop. An SSH session cannot observe the interactive window.
param(
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][string]$Scratch
)
$ErrorActionPreference = 'Stop'
if ([Diagnostics.Process]::GetCurrentProcess().SessionId -eq 0) {
    throw 'The Windows startup check requires an interactive desktop.'
}
$root = Join-Path $Scratch ([Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($root)
try {
    foreach ($sample in @('--devices empty', '--devices list --remote live:details',
                          '--devices list --terminal find --camera live', '--devices list --scheme contrast')) {
        $arguments = $sample + ' --user-data "' + $root + '" --quit-after 10'
        $app = Start-Process -FilePath $Executable -ArgumentList $arguments -PassThru
        try {
            $timer = [Diagnostics.Stopwatch]::StartNew()
            $shown = $false
            while (!$app.WaitForExit(150)) {
                if ($timer.Elapsed.TotalSeconds -gt 60) { throw "Startup check timed out for $sample" }
                $app.Refresh()
                if (!$app.HasExited -and $app.MainWindowHandle -ne 0 -and $app.Responding) {
                    $shown = $true
                }
            }
            if ($app.ExitCode -ne 0) { throw ('{0} exited with 0x{1:X8}' -f $sample, $app.ExitCode) }
            if (!$shown) { throw "No responsive window for $sample" }
            Write-Output "Passed $sample"
        } finally {
            if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }
            $app.Dispose()
        }
    }
} finally {
    Remove-Item -LiteralPath $root -Recurse -Force
}

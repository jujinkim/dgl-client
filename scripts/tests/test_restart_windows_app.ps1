$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$restart = Join-Path $PSScriptRoot '..\restart_windows_app.ps1'
$work = [IO.Directory]::CreateDirectory((Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())))
$built = Join-Path $work.FullName 'built.exe'
$release = Join-Path $work.FullName 'dgl-desktop.exe'

# Simulate exits at precise points while exercising real Windows file replacement.
function Get-Process {
    param($Name, $Id, $ErrorAction)
    if ($Id) {
        if ($case -eq 'denied') { return $process }
        return
    }
    $state.scans++
    if ($case -eq 'late' -and $state.scans -eq 1) { return }
    return $process
}

function Start-Process {
    param($FilePath, $WorkingDirectory)
    if ($FilePath -ne $release -or $WorkingDirectory -ne $work.FullName) { throw 'Unexpected launch' }
    $state.starts++
}

try {
    [IO.File]::WriteAllText($built, 'new')
    foreach ($case in 'closed', 'headless', 'timeout', 'duringClose', 'duringKill', 'duringWait', 'other', 'late', 'denied') {
        $state = @{ starts = 0; kills = 0; scans = 0; closed = $false }
        [IO.File]::WriteAllText($release, 'old')
        $lock = $null
        if ($case -eq 'late') { $lock = [IO.File]::OpenRead($release) }
        $process = [pscustomobject]@{ Id = 42; Handle = 1; Path = $release }
        if ($case -eq 'other') { $process.Path = $built }
        $process | Add-Member ScriptMethod Dispose {}
        $process | Add-Member ScriptMethod CloseMainWindow {
            if ($case -eq 'duringClose') { throw 'process no longer exists' }
            if ($case -eq 'closed') { $state.closed = $true }
            return $case -in 'closed', 'timeout'
        }
        $process | Add-Member ScriptMethod WaitForExit {
            if ($case -eq 'duringWait' -and $state.kills) { throw 'process no longer exists' }
            return $state.closed
        }
        $process | Add-Member ScriptMethod Kill {
            $state.kills++
            if ($case -eq 'denied') { throw 'access denied' }
            if ($case -eq 'duringKill') { throw 'process no longer exists' }
            if ($lock) { $lock.Dispose() }
            $state.closed = $true
        }
        try {
            & $restart $built $release $work.FullName
            if ($case -eq 'denied') { throw 'Expected termination error' }
            $expected = [int]($case -in 'headless', 'timeout', 'duringKill', 'duringWait', 'late')
            if ($state.kills -ne $expected -or $state.starts -ne 1 -or [IO.File]::ReadAllText($release) -ne 'new') {
                throw "Unexpected restart result for $case"
            }
        } catch {
            if ($case -ne 'denied' -or $_.Exception.Message -notmatch 'access denied' -or
                $state.starts -ne 0 -or [IO.File]::ReadAllText($release) -ne 'old') { throw }
        } finally {
            if ($lock) { $lock.Dispose() }
        }
        Write-Host "PASS $case"
    }
} finally {
    [IO.File]::Delete($built)
    [IO.File]::Delete($release)
    $work.Delete()
}

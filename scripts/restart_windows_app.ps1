param(
    [Parameter(Mandatory)][string]$BuiltExecutable,
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][string]$WorkingDirectory
)
$ErrorActionPreference = 'Stop'

function Stop-DglReleaseProcesses {
    param([string]$ReleasePath)

    foreach ($app in @(Get-Process -Name 'dgl-desktop' -ErrorAction SilentlyContinue)) {
        $appId = $app.Id
        try {
            if ($app.Path -ne $ReleasePath) { continue }
            # Keep a handle to this instance through close, wait and kill.
            $null = $app.Handle
            if ($app.WaitForExit(0)) { continue }
            Write-Host "Closing DGL (PID $appId)..."
            if ($app.CloseMainWindow() -and $app.WaitForExit(5000)) { continue }
            if ($app.WaitForExit(0)) { continue }
            Write-Host "Stopping remaining DGL process (PID $appId)..."
            $app.Kill()
            if (-not $app.WaitForExit(5000)) { throw "DGL (PID $appId) did not exit." }
        } catch {
            # An exited Process object can throw even when querying HasExited.
            # Check the live process list without sending a signal to a recycled PID.
            $live = Get-Process -Id $appId -ErrorAction SilentlyContinue
            if ($null -ne $live) {
                try {
                    if ($live.Path -eq $ReleasePath) { throw }
                } finally {
                    $live.Dispose()
                }
            }
        } finally {
            $app.Dispose()
        }
    }
}

[IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($Executable)) | Out-Null
$candidate = "$Executable.$([guid]::NewGuid()).tmp"
try {
    # Copy before closing the app. A Cargo artifact may be hard-linked to its build cache.
    [IO.File]::Copy($BuiltExecutable, $candidate)
    Stop-DglReleaseProcesses $Executable
    $timer = [Diagnostics.Stopwatch]::new()
    while ($true) {
        try {
            if ([IO.File]::Exists($Executable)) {
                [IO.File]::Replace($candidate, $Executable, [System.Management.Automation.Language.NullString]::Value)
            } else {
                [IO.File]::Move($candidate, $Executable)
            }
            break
        } catch [IO.IOException], [UnauthorizedAccessException] {
            if (-not $timer.IsRunning) {
                Write-Host "Waiting for Windows to release '$Executable'..."
                $timer.Start()
            }
            if ($timer.Elapsed.TotalSeconds -ge 15) {
                throw "Could not replace '$Executable' after 15 seconds: $($_.Exception.GetBaseException().Message)"
            }
            Start-Sleep -Milliseconds 250
            Stop-DglReleaseProcesses $Executable
        }
    }
    Start-Process -FilePath $Executable -WorkingDirectory $WorkingDirectory
} finally {
    [IO.File]::Delete($candidate)
}

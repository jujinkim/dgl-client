param(
    [Parameter(Mandatory)][string]$BuiltExecutable,
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][string]$WorkingDirectory
)
$ErrorActionPreference = 'Stop'

[IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($Executable)) | Out-Null
$candidate = "$Executable.$([guid]::NewGuid()).tmp"
try {
    # Copy before closing the app. A Cargo artifact may be hard-linked to its build cache.
    [IO.File]::Copy($BuiltExecutable, $candidate)
    $apps = Get-Process -Name 'dgl-desktop' -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Executable }
    foreach ($app in $apps) {
        Write-Host "Closing DGL (PID $($app.Id))..."
        try {
            if ($app.CloseMainWindow() -and $app.WaitForExit(5000)) { continue }
            if (-not $app.HasExited) {
                Write-Host "Stopping DGL (PID $($app.Id)) after the close request."
                $app.Kill()
            }
        } catch {
            # The process may have exited between the close request and Kill().
            if (-not $app.HasExited) { throw }
        }
        if (-not $app.WaitForExit(5000)) { throw "DGL (PID $($app.Id)) did not exit." }
    }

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
        }
    }
    Start-Process -FilePath $Executable -WorkingDirectory $WorkingDirectory
} finally {
    [IO.File]::Delete($candidate)
}

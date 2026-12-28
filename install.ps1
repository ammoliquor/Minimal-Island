# Builds Island (release) and installs it to %LOCALAPPDATA%\Programs\Island, then starts it.
# The installed copy is what Claude Code's hooks and the "Start with Windows" entry point at,
# so rebuilding never breaks them. Usage:  powershell -ExecutionPolicy Bypass -File install.ps1 [-NoBuild]
param([switch]$NoBuild)
$ErrorActionPreference = 'Stop'

$mingw = Join-Path $env:LOCALAPPDATA 'Microsoft\WinGet\Packages\BrechtSanders.WinLibs.POSIX.UCRT_Microsoft.Winget.Source_8wekyb3d8bbwe\mingw64\bin'
$env:PATH = "$env:USERPROFILE\.cargo\bin;$mingw;$env:PATH"

Push-Location $PSScriptRoot
try {
    if (-not $NoBuild) {
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "build failed" }
    }
    $dest = Join-Path $env:LOCALAPPDATA 'Programs\Island'
    New-Item -ItemType Directory -Force $dest | Out-Null

    # Stop only the installed copy before replacing it.
    Get-Process island -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and ($_.Path -like "$dest\*") } |
        ForEach-Object { $_.Kill(); $_.WaitForExit(3000) | Out-Null }

    Copy-Item target\release\island.exe, target\release\islandctl.exe $dest -Force
    Start-Process (Join-Path $dest 'island.exe')
    Write-Host "Installed to $dest and started."
} finally {
    Pop-Location
}

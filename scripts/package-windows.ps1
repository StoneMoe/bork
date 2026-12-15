[CmdletBinding()]
param(
    [string]$Executable,
    [string]$OutputDirectory = 'build\bin'
)

$ErrorActionPreference = "Stop"
Push-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
try {
    if (!$Executable) {
        $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
        $Executable = Join-Path $target 'release\bork.exe'
    }
    & "$PSScriptRoot\check-windows-runtime.ps1" -Executable $Executable
    $bin = (New-Item -ItemType Directory -Path $OutputDirectory -Force).FullName
    Copy-Item -LiteralPath $Executable -Destination "$bin\bork.exe" -Force
} finally {
    Pop-Location
}

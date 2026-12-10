$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
$Dist = Join-Path $Root "dist/windows"

Push-Location $Root
try {
    cargo build --release --locked
    if ($LASTEXITCODE -ne 0) {
        throw "Cargo failed to build Pacify.exe."
    }
}
finally {
    Pop-Location
}

New-Item -ItemType Directory -Force -Path $Dist | Out-Null
Copy-Item (Join-Path $Root "target/release/pacify.exe") (Join-Path $Dist "Pacify.exe") -Force

Write-Output "Built $(Join-Path $Dist 'Pacify.exe')"

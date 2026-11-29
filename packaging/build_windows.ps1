$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
$Dist = Join-Path $Root "dist/windows"
$Work = Join-Path $env:RUNNER_TEMP "pacify-pyinstaller"

python -c "import tkinter"
if ($LASTEXITCODE -ne 0) {
    throw "The selected Python installation must include Tcl/Tk."
}

New-Item -ItemType Directory -Force -Path $Dist | Out-Null
$PyInstallerArgs = @(
    "--clean",
    "--noconfirm",
    "--onefile",
    "--windowed",
    "--name", "Pacify",
    "--paths", $Root,
    "--distpath", $Dist,
    "--workpath", $Work,
    (Join-Path $Root "packaging/launcher.py")
)
python -m PyInstaller @PyInstallerArgs

if ($LASTEXITCODE -ne 0) {
    throw "PyInstaller failed to build Pacify.exe."
}

Write-Output "Built $(Join-Path $Dist 'Pacify.exe')"

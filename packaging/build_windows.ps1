$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$Python = Get-Command python -ErrorAction SilentlyContinue
if (-not $Python) {
    throw "Python 3 is required to build Pacify for Windows."
}

& $Python.Source -c "import tkinter, PyInstaller" 2>$null
if ($LASTEXITCODE -ne 0) {
    throw "Install a Python 3 build with Tk and PyInstaller: python -m pip install pyinstaller"
}

$Output = Join-Path $Root "dist\windows"
$Work = Join-Path ([System.IO.Path]::GetTempPath()) `
    ("pacify-pyinstaller-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $Output | Out-Null
$env:PYTHONPATH = $Root
try {
    & $Python.Source -m PyInstaller --clean --noconfirm --windowed --onedir `
        --name Pacify --distpath $Output --workpath $Work `
        (Join-Path $Root "packaging\launcher.py")
    if ($LASTEXITCODE -ne 0) {
        throw "PyInstaller failed to build Pacify for Windows."
    }
}
finally {
    Remove-Item -LiteralPath $Work -Recurse -Force -ErrorAction SilentlyContinue
}
Write-Output "Built $(Join-Path $Output 'Pacify\Pacify.exe')"

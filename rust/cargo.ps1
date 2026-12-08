# Run cargo with a MinGW toolchain on PATH.
#
# The windows-gnu Rust toolchain needs dlltool and as.exe for Windows API imports. rustup's
# bundled dlltool cannot find an assembler, so point GFN_MINGW at a MinGW-w64 bin folder
# (WinLibs works; default: %USERPROFILE%\dev\winlibs\mingw64\bin).
#
#   .\cargo.ps1 test
#   .\cargo.ps1 build --release
param([Parameter(ValueFromRemainingArguments = $true)] [string[]] $CargoArgs)
$ErrorActionPreference = 'Stop'
$mingw = if ($env:GFN_MINGW) { $env:GFN_MINGW } else { Join-Path $env:USERPROFILE 'dev\winlibs\mingw64\bin' }
if (-not (Test-Path (Join-Path $mingw 'as.exe'))) {
    throw "MinGW-w64 not found in $mingw. Set GFN_MINGW to a folder containing as.exe and dlltool.exe."
}
$env:PATH = "$mingw;$env:USERPROFILE\.cargo\bin;$env:PATH"
Push-Location $PSScriptRoot
try { & cargo @CargoArgs; exit $LASTEXITCODE } finally { Pop-Location }

# Build the release ZIP and its SHA-256 file: both programs, the installers, the docs and the font.
#
#   .\tools\Build-Release.ps1 -Version 0.4.0      writes to rust\target\dist
param([Parameter(Mandatory)] [ValidatePattern('^\d+\.\d+\.\d+$')] [string]$Version)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if ((Get-Content -LiteralPath (Join-Path $root "rust\Cargo.toml") -Raw) -notmatch "(?m)^version = `"$([regex]::Escape($Version))`"") {
    throw "rust\Cargo.toml has another version than $Version."
}
& (Join-Path $root 'rust\cargo.ps1') build --release
if ($LASTEXITCODE) { throw 'The release build failed.' }

$name = "GFN_Flow-$Version"
$dist = Join-Path $root 'rust\target\dist'
$stage = Join-Path $dist $name
if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
$files = @('Install-Windows.ps1', 'Install-Windows-Vpn.ps1', 'LICENSE', 'THIRD_PARTY_NOTICES.md', 'README.md', 'tools\Get-Font.ps1',
    'assets\gfn-flow.png') + @(Get-ChildItem -LiteralPath (Join-Path $root 'docs'), (Join-Path $root 'licenses') -File -Recurse |
    ForEach-Object { $_.FullName.Substring($root.Length + 1) })
foreach ($file in $files) {
    $target = Join-Path $stage $file
    [void][IO.Directory]::CreateDirectory((Split-Path -Parent $target))
    Copy-Item -LiteralPath (Join-Path $root $file) -Destination $target
}
foreach ($exe in 'gfn-flow.exe', 'GFNFlowVpn.exe') { Copy-Item -LiteralPath (Join-Path $root "rust\target\release\$exe") -Destination $stage }
& (Join-Path $PSScriptRoot 'Get-Font.ps1') -Destination (Join-Path $stage 'assets\fonts') -Cache (Join-Path $root 'assets\fonts')

$zip = Join-Path $dist "$name.zip"
if (Test-Path -LiteralPath $zip) { Remove-Item -LiteralPath $zip -Force }
Compress-Archive -LiteralPath $stage -DestinationPath $zip
$hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
[IO.File]::WriteAllText((Join-Path $dist "$name.sha256"), "$hash  $name.zip`n")
Write-Output $zip

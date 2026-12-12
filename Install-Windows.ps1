# Install or update GFN Flow for the current user. No administrator rights are needed.
#
#   .\Install-Windows.ps1                  from a release ZIP, or built from this source
#   .\Install-Windows.ps1 -StartOnSignIn   also start it with Windows
#   .\Install-Windows.ps1 -Launch          open Macro Studio afterwards
#
# Macros, settings and accounts are kept: they live in %APPDATA% and the Windows credential store.
param(
    [switch]$StartOnSignIn,
    [switch]$Launch,
    [switch]$NoBuild
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$install = Join-Path $env:LOCALAPPDATA 'Programs\GFNFlow'

$exe = Join-Path $root 'gfn-flow.exe'
if (!(Test-Path -LiteralPath $exe)) {
    $exe = Join-Path $root 'rust\target\release\gfn-flow.exe'
    if (!$NoBuild) {
        & (Join-Path $root 'rust\cargo.ps1') build --release
        if ($LASTEXITCODE) { throw 'The release build failed.' }
    }
    if (!(Test-Path -LiteralPath $exe)) { throw "No release build at $exe. Run without -NoBuild." }
}

$app = Join-Path $install ('app-' + [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss-fff'))
$earlier = @(Get-ChildItem -LiteralPath $install -Directory -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -match '^(app|rust)-\d{8}-' })
[void][IO.Directory]::CreateDirectory((Join-Path $app 'assets'))
Copy-Item -LiteralPath $exe -Destination $app
foreach ($name in 'LICENSE', 'THIRD_PARTY_NOTICES.md') { Copy-Item -LiteralPath (Join-Path $root $name) -Destination $app }
Copy-Item -LiteralPath (Join-Path $root 'licenses') -Destination $app -Recurse
$cache = @(Join-Path $root 'assets\fonts') + @($earlier | ForEach-Object { Join-Path $_.FullName 'assets\fonts' })
& (Join-Path $root 'tools\Get-Font.ps1') -Destination (Join-Path $app 'assets\fonts') -Cache $cache
$target = Join-Path $app 'gfn-flow.exe'

# Stop the running copy, also the Python version that came before this one.
Get-CimInstance Win32_Process | Where-Object {
    ($_.CommandLine -like '*GFNFlow*windows_entry.pyw*') -or ($_.Name -eq 'gfn-flow.exe' -and $_.ExecutablePath -like "$install\*")
} | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
Start-Sleep -Seconds 1

$shell = New-Object -ComObject WScript.Shell
$startup = Join-Path ([Environment]::GetFolderPath('Startup')) 'GFN Flow.lnk'
$links = @{ (Join-Path ([Environment]::GetFolderPath('Programs')) 'GFN Flow.lnk') = 'manage' }
if ($StartOnSignIn -or (Test-Path -LiteralPath $startup)) { $links[$startup] = 'daemon' }
foreach ($link in $links.GetEnumerator()) {
    $shortcut = $shell.CreateShortcut($link.Key)
    $shortcut.TargetPath = $target
    $shortcut.Arguments = $link.Value
    $shortcut.WorkingDirectory = $app
    $shortcut.Description = 'GFN Flow macro library'
    $shortcut.IconLocation = "$target,0"
    $shortcut.Save()
}

foreach ($folder in $earlier) { Remove-Item -LiteralPath $folder.FullName -Recurse -Force -ErrorAction SilentlyContinue }
Start-Process -FilePath $target -ArgumentList $(if ($Launch) { 'manage' } else { 'daemon' }) -WorkingDirectory $app
Write-Output "GFN Flow installed: $app"

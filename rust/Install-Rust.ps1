# Install the native (Rust) build of GFN Flow beside the Python one.
#
#   .\rust\Install-Rust.ps1            build, then install to %LOCALAPPDATA%\Programs\GFNFlow\rust-<time>
#   .\rust\Install-Rust.ps1 -Switch    also point the Start menu and sign-in shortcuts at it,
#                                      stop the Python daemon and start the native one
#   .\Install-Windows.ps1              switches back to the Python app (it rewrites the shortcuts)
#
# Both builds read the same data (%APPDATA%\MacroStudioNative and %LOCALAPPDATA%\MacroStudioNative),
# so switching either way keeps every macro and setting. Run it from a normal PowerShell window:
# no administrator rights are needed.
param(
    [switch]$Switch,
    [switch]$NoBuild,
    [string]$Destination = (Join-Path $env:LOCALAPPDATA 'Programs\GFNFlow')
)

$ErrorActionPreference = 'Stop'
$rust = $PSScriptRoot
$root = Split-Path -Parent $rust
$exe = Join-Path $rust 'target\release\gfn-flow.exe'

if (!$NoBuild) {
    & (Join-Path $rust 'cargo.ps1') build --release
    if ($LASTEXITCODE) { throw 'The release build failed.' }
}
if (!(Test-Path -LiteralPath $exe)) { throw "No release build at $exe. Run without -NoBuild." }

# The app font (Pretendard, pinned like tools\fetch_font.py): reused from this folder or an
# installed copy when the checksum matches, downloaded otherwise.
$fontSource = 'https://raw.githubusercontent.com/orioncactus/pretendard/v1.3.9/packages/pretendard/dist/'
$fonts = [ordered]@{
    'PretendardVariable.ttf' = @('public/variable/PretendardVariable.ttf', '3090ccde0442bb347aa7685d9ba8b17436a60682df6e8f92a9a670de14056e22')
    'Pretendard-OFL.txt'     = @('LICENSE.txt', 'b04538c9abec39a3db75108cf0af0fd9c77032fe8aa2cf38345b4d250e98e38e')
}
function Get-Font([string]$Name, [string]$Target) {
    $source, $digest = $fonts[$Name]
    $candidates = @(Join-Path $root "assets\fonts\$Name") +
        @(Get-ChildItem -LiteralPath $Destination -Directory -ErrorAction SilentlyContinue |
            ForEach-Object { Join-Path $_.FullName "assets\fonts\$Name" })
    foreach ($path in $candidates) {
        if ((Test-Path -LiteralPath $path) -and (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -eq $digest) {
            Copy-Item -LiteralPath $path -Destination $Target
            return
        }
    }
    Invoke-WebRequest -Uri ($fontSource + $source) -OutFile $Target -UseBasicParsing -TimeoutSec 45
    if ((Get-FileHash -LiteralPath $Target -Algorithm SHA256).Hash -ne $digest) {
        Remove-Item -LiteralPath $Target -Force
        throw "Upstream checksum mismatch for $Name."
    }
}

$app = Join-Path $Destination ('rust-' + [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss-fff'))
[void][IO.Directory]::CreateDirectory((Join-Path $app 'assets\fonts'))
Copy-Item -LiteralPath $exe -Destination $app
foreach ($name in 'LICENSE', 'THIRD_PARTY_NOTICES.md') { Copy-Item -LiteralPath (Join-Path $root $name) -Destination $app }
Copy-Item -LiteralPath (Join-Path $root 'licenses') -Destination $app -Recurse
Copy-Item -LiteralPath (Join-Path $root 'assets\gfn-flow.ico') -Destination (Join-Path $app 'assets')
Copy-Item -LiteralPath (Join-Path $root 'assets\fonts\NotoSans-OFL.txt') -Destination (Join-Path $app 'assets\fonts')
foreach ($name in $fonts.Keys) { Get-Font $name (Join-Path $app "assets\fonts\$name") }
$target = Join-Path $app 'gfn-flow.exe'
Write-Host "Installed: $app" -ForegroundColor Green

if (!$Switch) {
    Write-Output 'Shortcuts unchanged. Run again with -Switch to make it the app GFN Flow opens.'
    return
}

# Stop whichever daemon runs now: the Python one and any earlier native build.
Get-CimInstance Win32_Process | Where-Object {
    ($_.CommandLine -like '*GFNFlow*windows_entry.pyw*') -or ($_.Name -eq 'gfn-flow.exe' -and $_.ExecutablePath -ne $target)
} | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
Start-Sleep -Seconds 1

$shell = New-Object -ComObject WScript.Shell
$startup = Join-Path ([Environment]::GetFolderPath('Startup')) 'GFN Flow.lnk'
$links = @{ (Join-Path ([Environment]::GetFolderPath('Programs')) 'GFN Flow.lnk') = 'manage' }
if (Test-Path -LiteralPath $startup) { $links[$startup] = 'daemon' }
foreach ($link in $links.GetEnumerator()) {
    $shortcut = $shell.CreateShortcut($link.Key)
    $shortcut.TargetPath = $target
    $shortcut.Arguments = $link.Value
    $shortcut.WorkingDirectory = $app
    $shortcut.Description = 'GFN Flow macro library'
    $shortcut.IconLocation = "$target,0"
    $shortcut.Save()
}

# Earlier native builds are no longer used; Python app-* folders stay for switching back.
Get-ChildItem -LiteralPath $Destination -Directory -Filter 'rust-*' |
    Where-Object { $_.FullName -ne $app } |
    ForEach-Object { Remove-Item -LiteralPath $_.FullName -Recurse -Force -ErrorAction SilentlyContinue }

Start-Process -FilePath $target -ArgumentList 'daemon' -WorkingDirectory $app
Write-Output 'GFN Flow now opens the native build. .\Install-Windows.ps1 switches back.'

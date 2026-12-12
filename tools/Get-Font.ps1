# Put the app font (Pretendard, pinned to one upstream release) and its license in a folder.
# Uses a copy from $Cache folders when its checksum matches and downloads it otherwise.
param([Parameter(Mandatory)] [string]$Destination, [string[]]$Cache = @())

$ErrorActionPreference = 'Stop'
$source = 'https://raw.githubusercontent.com/orioncactus/pretendard/v1.3.9/packages/pretendard/dist/'
$files = [ordered]@{
    'PretendardVariable.ttf' = @('public/variable/PretendardVariable.ttf', '3090ccde0442bb347aa7685d9ba8b17436a60682df6e8f92a9a670de14056e22')
    'Pretendard-OFL.txt'     = @('LICENSE.txt', 'b04538c9abec39a3db75108cf0af0fd9c77032fe8aa2cf38345b4d250e98e38e')
}
[void][IO.Directory]::CreateDirectory($Destination)
foreach ($name in $files.Keys) {
    $path, $digest = $files[$name]
    $target = Join-Path $Destination $name
    $valid = { param($file) (Test-Path -LiteralPath $file) -and (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -eq $digest }
    if (& $valid $target) { continue }
    $copy = $Cache | ForEach-Object { Join-Path $_ $name } | Where-Object { & $valid $_ } | Select-Object -First 1
    if ($copy) {
        Copy-Item -LiteralPath $copy -Destination $target
        continue
    }
    Invoke-WebRequest -Uri ($source + $path) -OutFile $target -UseBasicParsing -TimeoutSec 45
    if (!(& $valid $target)) {
        Remove-Item -LiteralPath $target -Force
        throw "Upstream checksum mismatch for $name."
    }
}

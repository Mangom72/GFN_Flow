# Replaces the program files of an installed GFN Flow VPN service with the ones beside this script.
# Profiles, settings, the allowed user and a connected VPN tunnel are left alone. Any failure puts
# the previous files back. Run as administrator.
param([string]$Log)

$ErrorActionPreference = 'Stop'
$serviceName = 'GFNFlowVpn'
$root = Join-Path $env:ProgramFiles 'GFNFlowVpn'

function Write-Step([string]$Text) {
    Write-Output $Text
    if ($Log) { Add-Content -LiteralPath $Log -Value $Text -Encoding UTF8 }
}

function Update-Service {
    $principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
    if (!$principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'Open PowerShell as administrator to update the VPN service.'
    }
    $app = Join-Path $root 'app'
    $exe = Join-Path $root 'GFNFlowVpn.exe'
    $python = Join-Path $root 'python\python.exe'
    foreach ($path in $app, $exe, $python) {
        if (!(Test-Path -LiteralPath $path)) { throw 'The GFN Flow VPN service is not installed. Run Install-Windows-Vpn.ps1.' }
    }
    $compiler = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
    if (!(Test-Path -LiteralPath $compiler -PathType Leaf)) { throw 'The Windows .NET Framework compiler is unavailable.' }
    # The same files as Install-Windows-Vpn.ps1.
    $files = @('windows_vpn_service_worker.py','windows_vpn.py','windows_vpn_profiles.py','windows_host.py',
               'windows_input.py','detection.py','vpn_servers.py','macro_library.py','input_activity.py','tool_status.py',
               'login\gfn_login.py')
    $source = Join-Path $PSScriptRoot 'platform\windows\VpnService.cs'
    foreach ($path in @($files | ForEach-Object { Join-Path $PSScriptRoot $_ }) + $source) {
        if (!(Test-Path -LiteralPath $path -PathType Leaf)) { throw "The distribution is missing $path." }
    }

    $newExe = Join-Path $root 'GFNFlowVpn.new.exe'
    $backup = Join-Path $root 'previous'
    foreach ($path in $newExe, $backup) {
        if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Recurse -Force }
    }
    & $compiler /nologo /platform:x64 /target:exe "/out:$newExe" /reference:System.ServiceProcess.dll $source | Out-Null
    if ($LASTEXITCODE) { throw 'Could not build the VPN service.' }

    Write-Step 'Stopping the VPN service (a connected tunnel stays up).'
    Stop-Service -Name $serviceName
    try {
        [void][IO.Directory]::CreateDirectory($backup)
        Copy-Item -LiteralPath $app -Destination $backup -Recurse
        Copy-Item -LiteralPath $exe -Destination $backup
        foreach ($file in $files) {
            Copy-Item -LiteralPath (Join-Path $PSScriptRoot $file) -Destination (Join-Path $app $file) -Force
        }
        Copy-Item -LiteralPath $newExe -Destination $exe -Force
        & $python -I -B -X utf8 -c 'import windows_vpn_service_worker'
        if ($LASTEXITCODE) { throw 'The VPN worker failed to load.' }
        $administrators = [Security.Principal.SecurityIdentifier]::new('S-1-5-32-544')
        foreach ($item in @(Get-Item -LiteralPath $exe) + @(Get-ChildItem -LiteralPath $app -Recurse -Force)) {
            $acl = Get-Acl -LiteralPath $item.FullName
            if ($acl.GetOwner([Security.Principal.SecurityIdentifier]).Value -notin 'S-1-5-18','S-1-5-32-544') {
                $acl.SetOwner($administrators)
                Set-Acl -LiteralPath $item.FullName -AclObject $acl
            }
        }
        Start-Service -Name $serviceName
    } catch {
        $failure = $_
        Write-Step "Update failed, restoring the previous files: $failure"
        Stop-Service -Name $serviceName -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath (Join-Path $backup 'GFNFlowVpn.exe')) {
            Copy-Item -Path (Join-Path $backup 'app\*') -Destination $app -Recurse -Force
            Copy-Item -LiteralPath (Join-Path $backup 'GFNFlowVpn.exe') -Destination $exe -Force
        }
        Start-Service -Name $serviceName
        throw $failure
    } finally {
        Remove-Item -LiteralPath $newExe -Force -ErrorAction SilentlyContinue
    }
    Remove-Item -LiteralPath $backup -Recurse -Force
    Write-Step 'VPN service updated.'
}

try {
    Update-Service
} catch {
    if ($Log) { Add-Content -LiteralPath $Log -Value "ERROR: $_" -Encoding UTF8 }
    throw
}

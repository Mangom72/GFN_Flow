# Install or update the GFN Flow VPN service. Run as administrator.
#
# An update keeps the profiles, settings, allowed user and a connected VPN tunnel, and puts the
# previous program back if the new one does not start. It also replaces the earlier service that
# ran on Python, and removes that service's Python copy.
param(
    [string]$OwnerSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value,
    [string]$Log
)

$ErrorActionPreference = 'Stop'
$serviceName = 'GFNFlowVpn'
$root = Join-Path $env:ProgramFiles 'GFNFlowVpn'
$exe = Join-Path $root 'GFNFlowVpn.exe'
$administrators = [Security.Principal.SecurityIdentifier]::new('S-1-5-32-544')

function Write-Step([string]$Text) {
    Write-Output $Text
    if ($Log) { Add-Content -LiteralPath $Log -Value $Text -Encoding UTF8 }
}

function Set-Owner([string]$Path) {
    $acl = Get-Acl -LiteralPath $Path
    if ($acl.GetOwner([Security.Principal.SecurityIdentifier]).Value -notin 'S-1-5-18', 'S-1-5-32-544') {
        $acl.SetOwner($administrators)
        Set-Acl -LiteralPath $Path -AclObject $acl
    }
}

function Start-Vpn {
    Start-Service -Name $serviceName
    # A service that cannot read its files stops again right away.
    Start-Sleep -Seconds 2
    if ((Get-Service -Name $serviceName).Status -ne 'Running') { throw 'The VPN service did not keep running.' }
    # Only the allowed user can ask it something, so this needs the same account.
    $allowed = [IO.File]::ReadAllText((Join-Path $root 'owner.sid')).Trim()
    if ([Security.Principal.WindowsIdentity]::GetCurrent().User.Value -ne $allowed) { return }
    $rights = [IO.Pipes.PipeAccessRights]'ReadData, WriteData, Synchronize'
    $pipe = [IO.Pipes.NamedPipeClientStream]::new('.', 'GFNFlow.Vpn.v1', $rights, 'None', 'Identification', 'None')
    try {
        $pipe.Connect(15000)
        $pipe.WriteByte([byte][char]'p')
        $answer = [IO.StreamReader]::new($pipe).ReadLine()
    } finally { $pipe.Dispose() }
    if ($answer -notmatch '^\{"type":\s*"done"') { throw 'The VPN service did not answer.' }
}

function Install-Vpn([string]$Source) {
    $owner = [Security.Principal.SecurityIdentifier]::new($OwnerSid)
    if ($owner.Value -notmatch '^S-1-(5-21|12-1)-') { throw 'The allowed client must be a Windows user.' }
    if ((Test-Path -LiteralPath $root) -or (Get-Service -Name $serviceName -ErrorAction SilentlyContinue)) {
        throw 'A previous installation of the GFN Flow VPN service is incomplete and needs repair.'
    }
    $wireguard = Join-Path $env:ProgramFiles 'WireGuard\wireguard.exe'
    if (!(Test-Path -LiteralPath $wireguard -PathType Leaf)) { throw 'Install WireGuard for Windows first.' }
    $signature = Get-AuthenticodeSignature -LiteralPath $wireguard
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'WireGuard') {
        throw 'WireGuard did not pass publisher verification.'
    }

    # Only Windows and administrators may read the profiles or change the program.
    [void][IO.Directory]::CreateDirectory($root)
    $acl = [Security.AccessControl.DirectorySecurity]::new()
    $acl.SetAccessRuleProtection($true, $false)
    $acl.SetOwner($administrators)
    foreach ($sid in 'S-1-5-18', 'S-1-5-32-544') {
        $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
            [Security.Principal.SecurityIdentifier]::new($sid), 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow'))
    }
    Set-Acl -LiteralPath $root -AclObject $acl
    [void][IO.Directory]::CreateDirectory((Join-Path $root 'data\MacroStudioNative\vpn'))
    Copy-Item -LiteralPath $Source -Destination $exe
    [IO.File]::WriteAllText((Join-Path $root 'owner.sid'), $owner.Value, [Text.Encoding]::ASCII)
    foreach ($item in Get-ChildItem -LiteralPath $root -Recurse -Force) { Set-Owner $item.FullName }
    $service = @{ Name = $serviceName; BinaryPathName = ('"' + $exe + '"'); DisplayName = 'GFN Flow VPN'; StartupType = 'Automatic' }
    New-Service @service -Description 'Manages the WireGuard routes used by GFN Flow.' | Out-Null
    Start-Vpn
    Write-Step 'VPN service installed. Add a WireGuard profile in GFN Flow Settings.'
}

function Update-Vpn([string]$Source) {
    $previous = Join-Path $root 'GFNFlowVpn.previous.exe'
    Write-Step 'Stopping the VPN service (a connected tunnel stays up).'
    Stop-Service -Name $serviceName
    try {
        Copy-Item -LiteralPath $exe -Destination $previous -Force
        Copy-Item -LiteralPath $Source -Destination $exe -Force
        Set-Owner $exe
        Start-Vpn
    } catch {
        $failure = $_
        Write-Step "Update failed, restoring the previous program: $failure"
        Stop-Service -Name $serviceName -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath $previous) { Copy-Item -LiteralPath $previous -Destination $exe -Force }
        Start-Service -Name $serviceName
        throw $failure
    }
    Remove-Item -LiteralPath $previous -Force
    foreach ($name in 'app', 'python', 'previous') {
        $folder = Join-Path $root $name
        if (Test-Path -LiteralPath $folder) { Remove-Item -LiteralPath $folder -Recurse -Force }
    }
    Write-Step 'VPN service updated.'
}

try {
    $principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
    if (!$principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'Open PowerShell as administrator to set up the VPN service.'
    }
    $source = @('GFNFlowVpn.exe', 'rust\target\release\GFNFlowVpn.exe') | ForEach-Object { Join-Path $PSScriptRoot $_ } |
        Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
    if (!$source) { throw 'GFNFlowVpn.exe is missing. Build it with .\rust\cargo.ps1 build --release.' }
    & $source check | Out-Null
    if ($LASTEXITCODE) { throw 'GFNFlowVpn.exe does not run on this PC.' }
    if ((Test-Path -LiteralPath $exe) -and (Get-Service -Name $serviceName -ErrorAction SilentlyContinue)) {
        Update-Vpn $source
    } else {
        Install-Vpn $source
    }
} catch {
    if ($Log) { Add-Content -LiteralPath $Log -Value "ERROR: $_" -Encoding UTF8 }
    throw
}

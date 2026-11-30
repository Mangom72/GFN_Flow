param([switch] $StatusOnly)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$network = [Windows.Networking.Connectivity.NetworkInformation, Windows.Networking.Connectivity, ContentType=WindowsRuntime]
$manager = [Windows.Networking.NetworkOperators.NetworkOperatorTetheringManager, Windows.Networking.NetworkOperators, ContentType=WindowsRuntime]
$resultType = [Windows.Networking.NetworkOperators.NetworkOperatorTetheringOperationResult, Windows.Networking.NetworkOperators, ContentType=WindowsRuntime]
$profile = $network::GetInternetConnectionProfile()
if (!$profile) { throw 'No active internet profile.' }
$tethering = $manager::CreateFromConnectionProfile($profile)
$state = $tethering.TetheringOperationalState.ToString()
if ($StatusOnly) {
    Write-Output $state
    exit 0
}
if ($state -notin 'On','Off') { throw 'Windows hotspot state is unavailable.' }
if ($state -eq 'Off' -and $manager::GetTetheringCapabilityFromConnectionProfile($profile).ToString() -ne 'Enabled') {
    throw 'Windows Mobile Hotspot is unavailable on the current network.'
}
$operation = if ($state -eq 'On') { $tethering.StopTetheringAsync() } else { $tethering.StartTetheringAsync() }
$asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.IsGenericMethodDefinition -and $_.GetParameters().Count -eq 1 -and
    $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
} | Select-Object -First 1
$task = $asTask.MakeGenericMethod($resultType).Invoke($null, @($operation))
if (!$task.Wait(20000) -or $task.Result.Status.ToString() -ne 'Success') {
    throw 'Windows could not switch Mobile Hotspot.'
}
Write-Output $tethering.TetheringOperationalState.ToString()

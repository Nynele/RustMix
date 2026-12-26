# Detaches ONLY RustMix virtual USB/IP devices (VID 1209, PID 524x).
# Never passes `detach --all` so other apps sharing usbip-win2 are unaffected.
$ErrorActionPreference = "SilentlyContinue"
$exe = Join-Path $env:ProgramFiles "USBip\usbip.exe"
if (-not (Test-Path $exe)) {
    Write-Output "usbip-win2 not installed; nothing to detach."
    exit 0
}
$lines = & $exe port 2>$null
$currentPort = $null
$detached = 0
foreach ($line in $lines) {
    if ($line -match "^Port\s+(\d+):") {
        $currentPort = $Matches[1]
    } elseif ($null -ne $currentPort -and $line -match "1209:524[0-9a-fA-F]") {
        Write-Output "Detaching RustMix USB/IP port $currentPort..."
        & $exe detach --port $currentPort 2>$null | Out-Null
        $detached++
        $currentPort = $null
    }
}
Write-Output "Detached $detached RustMix virtual device port(s)."

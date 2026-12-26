# Detaches ONLY RustMix virtual USB/IP audio devices (VID 1209, PID 524d-5251).
# Never runs `usbip detach --all` so other apps sharing usbip-win2 are unaffected.
[CmdletBinding()]
param()

$ErrorActionPreference = 'Continue'

$usbipExe = Join-Path $env:ProgramFiles 'USBip\usbip.exe'
if (-not (Test-Path -LiteralPath $usbipExe)) {
    Write-Output "usbip-win2 not installed; no virtual devices to detach."
    exit 0
}

$output = & $usbipExe port 2>&1 | Out-String
if ($LASTEXITCODE -ne 0) {
    Write-Output "usbip port returned exit code ${LASTEXITCODE}: $($output.Trim())"
    exit 0
}

$currentPort = $null
$portsToDetach = [System.Collections.Generic.List[int]]::new()

foreach ($line in ($output -split "`r?`n")) {
    if ($line -match '^\s*Port\s+(\d+)\s*:') {
        $currentPort = [int]$matches[1]
    }
    elseif ($null -ne $currentPort -and $line -match '\(1209:52(?:4[d-fD-F]|5[01])\)') {
        if (-not $portsToDetach.Contains($currentPort)) {
            $portsToDetach.Add($currentPort)
        }
        $currentPort = $null
    }
}

if ($portsToDetach.Count -eq 0) {
    Write-Output "No active RustMix virtual USB/IP devices found."
    exit 0
}

foreach ($port in $portsToDetach) {
    Write-Output "Detaching RustMix virtual device on usbip port $port..."
    $res = & $usbipExe detach --port $port 2>&1 | Out-String
    if ($LASTEXITCODE -eq 0) {
        Write-Output "Detached port $port."
    }
    else {
        Write-Output "Warning: failed to detach port ${port}: $($res.Trim())"
    }
}

exit 0

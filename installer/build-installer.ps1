# Builds RustMix-Setup.exe reproducibly using NSIS (makensis).
# Stages:
#   - rustmix-winui.exe + self-contained Windows App SDK runtime DLLs/PRIs/locales
#   - Unmodified WHLK-signed USBip-0.9.8.1-x64.exe (SHA-256 verified)
#   - LICENSE (PolyForm Noncommercial 1.0.0), THIRD_PARTY_NOTICES.md, THIRD_PARTY_USBIP_BSD2.txt
[CmdletBinding()]
param(
    [string]$Version = "0.1.0",
    [string]$ReleaseDir,
    [string]$UsbipInstallerPath,
    [string]$LicensePath,
    [string]$ThirdPartyNoticesPath,
    [string]$OutFile,
    [switch]$DownloadUsbipIfMissing
)

$ErrorActionPreference = 'Stop'

$InstallerRoot = $PSScriptRoot
$RepoRoot = Split-Path -Parent $InstallerRoot
$StageDir = Join-Path $InstallerRoot 'stage'

$ExpectedUsbipSha256 = '38CAD6D4432B52D5BB9409D9AD03B72FDFFC4ADA4CD3A48FBECA1A2752A8518A'
$UsbipFileName = 'USBip-0.9.8.1-x64.exe'
$UsbipDownloadUrl = 'https://github.com/vadimgrn/usbip-win2/releases/download/v.0.9.8.1/USBip-0.9.8.1-x64.exe'

if (-not $ReleaseDir) {
    $ReleaseDir = Join-Path $RepoRoot 'target\release'
}
if (-not $UsbipInstallerPath) {
    $UsbipInstallerPath = Join-Path $InstallerRoot "vendor\$UsbipFileName"
}
if (-not $LicensePath) {
    $LicensePath = Join-Path $RepoRoot 'LICENSE'
}
if (-not $ThirdPartyNoticesPath) {
    $ThirdPartyNoticesPath = Join-Path $RepoRoot 'THIRD_PARTY_NOTICES.md'
}
if (-not $OutFile) {
    $OutFile = Join-Path $InstallerRoot 'dist\RustMix-Setup.exe'
}

# Locate makensis
$Makensis = (Get-Command makensis -ErrorAction SilentlyContinue).Source
if (-not $Makensis) {
    $candidates = @(
        "${env:ProgramFiles(x86)}\NSIS\makensis.exe",
        "$env:ProgramFiles\NSIS\makensis.exe"
    )
    $Makensis = $candidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
}
if (-not $Makensis) {
    throw "makensis.exe not found. Install NSIS (e.g. winget install NSIS.NSIS)."
}

# Verify app binary
$AppExe = Join-Path $ReleaseDir 'rustmix-winui.exe'
if (-not (Test-Path -LiteralPath $AppExe)) {
    throw "rustmix-winui.exe not found at '$AppExe'. Build with: cargo build --release -p rustmix-winui --features self-contained"
}

# Obtain and verify unmodified usbip-win2 installer
if (-not (Test-Path -LiteralPath $UsbipInstallerPath)) {
    if ($DownloadUsbipIfMissing) {
        $vendorDir = Split-Path -Parent $UsbipInstallerPath
        New-Item -ItemType Directory -Force -Path $vendorDir | Out-Null
        Write-Host "Downloading unmodified usbip-win2 installer from $UsbipDownloadUrl..."
        Invoke-WebRequest -Uri $UsbipDownloadUrl -OutFile $UsbipInstallerPath -UseBasicParsing
    }
    else {
        throw "usbip-win2 installer not found at '$UsbipInstallerPath'. Pass -UsbipInstallerPath or -DownloadUsbipIfMissing."
    }
}

$actualHash = (Get-FileHash -LiteralPath $UsbipInstallerPath -Algorithm SHA256).Hash
if ($actualHash -ne $ExpectedUsbipSha256) {
    throw "SHA-256 mismatch for $UsbipFileName! Expected $ExpectedUsbipSha256, got $actualHash."
}

$sig = Get-AuthenticodeSignature -LiteralPath $UsbipInstallerPath
if ($sig.Status -ne 'Valid') {
    throw "Authenticode signature for $UsbipFileName is not Valid (Status: $($sig.Status))."
}
Write-Host "Verified $UsbipFileName (SHA-256 OK, Authenticode Valid: $($sig.SignerCertificate.Subject))"

# Prepare clean staging directory
if (Test-Path -LiteralPath $StageDir) {
    Remove-Item -LiteralPath $StageDir -Recurse -Force
}
$StageApp = Join-Path $StageDir 'app'
$StageVendor = Join-Path $StageDir 'vendor'
New-Item -ItemType Directory -Force -Path $StageApp, $StageVendor | Out-Null

# Stage rustmix-winui.exe + self-contained Windows App SDK runtime root files
Write-Host "Staging rustmix-winui.exe and self-contained Windows App SDK runtime..."
Copy-Item -LiteralPath $AppExe -Destination (Join-Path $StageApp 'rustmix-winui.exe') -Force

$RuntimeExtensions = @('.dll', '.pri', '.winmd', '.xbf')
Get-ChildItem -LiteralPath $ReleaseDir -File | Where-Object {
    $RuntimeExtensions -contains $_.Extension.ToLowerInvariant()
} | ForEach-Object {
    Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $StageApp $_.Name) -Force
}

# Stage Windows App SDK runtime subdirectories (Microsoft.UI.Xaml + locale resource dirs)
$ExcludeDirs = @('.fingerprint', 'build', 'deps', 'examples', 'incremental', 'tmp')
Get-ChildItem -LiteralPath $ReleaseDir -Directory | Where-Object {
    $ExcludeDirs -notcontains $_.Name
} | ForEach-Object {
    Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $StageApp $_.Name) -Recurse -Force
}

# Stage license, notices, and helper script
Copy-Item -LiteralPath $LicensePath -Destination (Join-Path $StageDir 'LICENSE') -Force
if (Test-Path -LiteralPath $ThirdPartyNoticesPath) {
    Copy-Item -LiteralPath $ThirdPartyNoticesPath -Destination (Join-Path $StageDir 'THIRD_PARTY_NOTICES.md') -Force
}
else {
    Copy-Item -LiteralPath (Join-Path $InstallerRoot 'THIRD_PARTY_USBIP_BSD2.txt') -Destination (Join-Path $StageDir 'THIRD_PARTY_NOTICES.md') -Force
}
Copy-Item -LiteralPath (Join-Path $InstallerRoot 'THIRD_PARTY_USBIP_BSD2.txt') -Destination (Join-Path $StageDir 'THIRD_PARTY_USBIP_BSD2.txt') -Force
Copy-Item -LiteralPath (Join-Path $InstallerRoot 'detach-rustmix-devices.ps1') -Destination (Join-Path $StageDir 'detach-rustmix-devices.ps1') -Force

# Stage unmodified usbip-win2 installer
Copy-Item -LiteralPath $UsbipInstallerPath -Destination (Join-Path $StageVendor $UsbipFileName) -Force

# Ensure output directory exists
$OutDir = Split-Path -Parent $OutFile
if ($OutDir) {
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
}

# Compile NSIS installer
$NsiScript = Join-Path $InstallerRoot 'RustMix.nsi'
Write-Host "Compiling $OutFile with NSIS ($Makensis)..."
& $Makensis "/DAPP_VERSION=$Version" "/DSTAGE_DIR=$StageDir" "/DOUT_FILE=$OutFile" $NsiScript
if ($LASTEXITCODE -ne 0) {
    throw "makensis failed with exit code $LASTEXITCODE"
}

$outInfo = Get-Item -LiteralPath $OutFile
$sizeMb = [Math]::Round($outInfo.Length / 1MB, 2)
Write-Host "SUCCESS: Built $($outInfo.FullName) ($sizeMb MB)"

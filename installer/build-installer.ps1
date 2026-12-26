#Requires -Version 5.1
<#
.SYNOPSIS
    Builds the RustMix NSIS installer (RustMix-Setup.exe).
.DESCRIPTION
    1. Ensures pinned, unmodified usbip-win2 installer is present and matches SHA-256.
    2. Builds rustmix-winui with --release --features self-contained (unless -SkipBuild).
    3. Stages rustmix-winui.exe + self-contained Windows App SDK runtime DLLs.
    4. Compiles installer\RustMix.nsi via makensis into installer\out\RustMix-Setup.exe.
#>
param(
    [string]$Version = "0.1.0",
    [switch]$SkipBuild,
    [switch]$SkipUsbipDownload
)

$ErrorActionPreference = "Stop"

$RootDir   = Resolve-Path (Join-Path $PSScriptRoot "..")
$StageDir  = Join-Path $PSScriptRoot "stage"
$VendorDir = Join-Path $PSScriptRoot "vendor"
$OutDir    = Join-Path $PSScriptRoot "out"
$OutFile   = Join-Path $OutDir "RustMix-Setup.exe"

$UsbipFile = "USBip-0.9.8.1-x64.exe"
$UsbipUrl  = "https://github.com/vadimgrn/usbip-win2/releases/download/v.0.9.8.1/$UsbipFile"
$UsbipHash = "38cad6d4432b52d5bb9409d9ad03b72fdffc4ada4cd3a48fbeca1a2752a8518a"

New-Item -ItemType Directory -Force -Path $VendorDir, $OutDir | Out-Null

# 1. Verify / download unmodified signed usbip-win2
$UsbipPath = Join-Path $VendorDir $UsbipFile
if (-not (Test-Path $UsbipPath)) {
    if ($SkipUsbipDownload) {
        throw "Missing $UsbipPath and -SkipUsbipDownload was set."
    }
    Write-Host "Downloading $UsbipUrl ..."
    Invoke-WebRequest -Uri $UsbipUrl -OutFile $UsbipPath -UseBasicParsing
}
$ActualHash = (Get-FileHash -Path $UsbipPath -Algorithm SHA256).Hash.ToLower()
if ($ActualHash -ne $UsbipHash) {
    throw "SHA-256 mismatch for $UsbipFile!`nExpected: $UsbipHash`nActual:   $ActualHash"
}
Write-Host "Verified $UsbipFile SHA-256: $ActualHash"

# 1b. Verify Cargo.toml workspace version matches installer -Version
$CargoTomlPath = Join-Path $RootDir "Cargo.toml"
$CargoToml = Get-Content -Path $CargoTomlPath -Raw
if ($CargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
    $CargoVer = $Matches[1].Trim()
    $CleanParamVer = ($Version -replace '^v', '').Trim()
    $CargoCore = $CargoVer -replace '-.*$', ''
    $ParamCore = $CleanParamVer -replace '-.*$', ''
    if ($CargoCore -ne $ParamCore) {
        throw "Version mismatch! Cargo.toml has '$CargoVer' but -Version is '$Version'. Bump Cargo.toml before building an installer."
    }
    Write-Host "Verified Cargo.toml version '$CargoVer' matches installer core '$ParamCore'."
}

# 2. Build self-contained release binary
if (-not $SkipBuild) {
    Write-Host "Building rustmix-winui (--release --features self-contained)..."
    & cargo build --manifest-path (Join-Path $RootDir "Cargo.toml") -p rustmix-winui --release --features self-contained
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
}

# 3. Stage app + self-contained Windows App SDK runtime
$ReleaseDir = Join-Path $RootDir "target\release"
$ExePath = Join-Path $ReleaseDir "rustmix-winui.exe"
if (-not (Test-Path $ExePath)) {
    throw "Missing built binary: $ExePath"
}

if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

Copy-Item -Path $ExePath -Destination $StageDir -Force

# Copy self-contained Windows App SDK runtime files from target/release
$RuntimeExclude = @("*.pdb", "*.d", "*.rlib", "*.lib", "*.exp", "*.lock", "rustmix.exe", "rustmix-winui.exe")
Get-ChildItem -Path $ReleaseDir -File | Where-Object {
    $name = $_.Name
    $skip = $false
    foreach ($pat in $RuntimeExclude) {
        if ($name -like $pat) { $skip = $true; break }
    }
    -not $skip
} | ForEach-Object {
    Copy-Item -Path $_.FullName -Destination $StageDir -Force
}

# Also copy any runtime subdirectories created by windows-reactor-setup (excluding cargo dirs)
$CargoDirs = @(".fingerprint", "build", "deps", "examples", "incremental")
Get-ChildItem -Path $ReleaseDir -Directory | Where-Object {
    $CargoDirs -notcontains $_.Name
} | ForEach-Object {
    Copy-Item -Path $_.FullName -Destination $StageDir -Recurse -Force
}

Write-Host "Staged files in ${StageDir}:"
$StagedItems = Get-ChildItem -Path $StageDir -Recurse -File
Write-Host ("  {0} files, {1:N2} MB total" -f $StagedItems.Count, (($StagedItems | Measure-Object Length -Sum).Sum / 1MB))

# 4. Find makensis and compile
$Makensis = (Get-Command makensis.exe -ErrorAction SilentlyContinue).Source
if (-not $Makensis) {
    $DefaultMakensis = "${env:ProgramFiles(x86)}\NSIS\makensis.exe"
    if (Test-Path $DefaultMakensis) { $Makensis = $DefaultMakensis }
}
if (-not $Makensis) {
    throw "makensis.exe not found. Install NSIS (winget install NSIS.NSIS or choco install nsis)."
}

# Compute 4-part VIProductVersion from semver (strip leading 'v' and any prerelease suffix)
$CleanVer = ($Version -replace '^v', '') -replace '-.*$', ''
$Parts = $CleanVer.Split('.')
while ($Parts.Count -lt 4) { $Parts += '0' }
$ViVersion = ($Parts[0..3] -join '.')

Write-Host "Compiling installer with $Makensis (version=$CleanVer, vi=$ViVersion)..."
& $Makensis `
    "/V2" `
    "/DAPP_VERSION=$CleanVer" `
    "/DAPP_VI_VERSION=$ViVersion" `
    "/DROOT_DIR=$RootDir" `
    "/DSTAGE_DIR=$StageDir" `
    "/DVENDOR_DIR=$VendorDir" `
    "/DOUT_FILE=$OutFile" `
    (Join-Path $PSScriptRoot "RustMix.nsi")

if ($LASTEXITCODE -ne 0) { throw "makensis failed with exit code $LASTEXITCODE" }

$Info = Get-Item $OutFile
$SetupHash = (Get-FileHash -Path $OutFile -Algorithm SHA256).Hash.ToLower()
Write-Host ""
Write-Host "Built:   $($Info.FullName)"
Write-Host ("Size:    {0:N2} MB ({1} bytes)" -f ($Info.Length / 1MB), $Info.Length)
Write-Host "SHA-256: $SetupHash"

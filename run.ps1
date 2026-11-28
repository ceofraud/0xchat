<#
.SYNOPSIS
    Build and run the 0xchat app.

.DESCRIPTION
    Compiles in the Rust builder image declared in Containerfile (Podman
    preferred, Docker fallback; Rust/MinGW not required on the host), then
    launches the resulting Windows binary. Pass -Release for the optimised
    build instead of debug. Builds are incremental (cargo's target dir is
    kept in a container volume between runs); pass -Clean to start from an
    empty target dir. The built exe is copied into bin\ in the checkout and
    launched from there; intermediate output stays under
    %LOCALAPPDATA%\0xchat-build (override with OXCHAT_BUILD_DIR).

.EXAMPLE
    .\run.ps1
    .\run.ps1 -Release
    .\run.ps1 -Clean
#>
param(
    [switch]$Release,
    [switch]$Clean,
    # Still accepted from old command lines; incremental is now the default.
    [switch]$NoClean
)

$Package = 'oxchat-egui'
$ExeName = '0xchat.exe'

$ErrorActionPreference = 'Stop'

$ProjectRoot = $PSScriptRoot
if (-not $ProjectRoot) { $ProjectRoot = (Get-Location).Path }

Write-Host "Project root : $ProjectRoot" -ForegroundColor Cyan

. (Join-Path $ProjectRoot 'tools\build-env.ps1')

# Single source of truth for the shipped version: also read by deploy.ps1 and
# embedded into the binary at compile time (crates/core/build.rs sets
# OXCHAT_VERSION, used by the CTCP VERSION reply in src/conn/ctcp.rs).
# Copied into the Cargo files here too, but only a deploy advances it.
$Version = Initialize-Version
Write-Host "Version      : $Version" -ForegroundColor Cyan

# Up front rather than afterwards: the script ends by running the app.
Remove-CheckoutBuildDirs

if ($Clean) { Clear-BuilderTarget }

$CargoArgs = @('build', '-p', $Package, '--target', 'x86_64-pc-windows-gnu')
if ($Release) { $CargoArgs += '--release' }
Write-Host "Building $Package in $ContainerImage..." -ForegroundColor Cyan
Invoke-BuilderContainer cargo @CargoArgs

$targetDir = if ($Release) { 'release' } else { 'debug' }
$exeRel = "x86_64-pc-windows-gnu/$targetDir/$ExeName"
Copy-BuilderOutput $exeRel
$builtExe = Join-Path $ContainerTargetDir $exeRel
if (-not (Test-Path $builtExe)) {
    throw "Built binary not found at $builtExe"
}

# Copy the finished exe into bin\ in the checkout, replacing the last one.
New-Item -ItemType Directory -Path $RunBinDir -Force | Out-Null
$exe = Join-Path $RunBinDir $ExeName
Copy-Item -Path $builtExe -Destination $exe -Force
Write-Host "Copied to    : $RunBinDir" -ForegroundColor Cyan

# Seed the example config next to the binary so the app launches pre-configured.
$configSrc = Join-Path $ProjectRoot 'config.json'
if (Test-Path $configSrc) {
    Copy-Item -Path $configSrc -Destination (Join-Path (Split-Path $exe) 'config.json') -Force
}

Write-Host "Launching $exe" -ForegroundColor Green
& $exe

<#
.SYNOPSIS
    Builds the Windows release packages of Hermes Client: an NSIS installer (per-user, no admin)
    and a portable zip.

.DESCRIPTION
    1. cargo build --release -p hermes-app (icon/version resources required);
    2. stages hermes.exe + LICENSE.txt + NOTICE.txt;
    3. dist/HermesClient-<version>-windows-x86_64-portable.zip  (hermes.exe at the root + portable.txt, the updater's marker);
    4. dist/HermesClient-<version>-windows-x86_64-setup.exe     (NSIS, packaging/windows/hermes.nsi).

    Requires NSIS 3 (makensis) for the installer: `winget install NSIS.NSIS`, `choco install nsis`,
    or pass -Makensis <path>. Use -SkipInstaller to build only the zip.

.EXAMPLE
    pwsh scripts/package-windows.ps1
    pwsh scripts/package-windows.ps1 -SkipBuild -SkipInstaller
#>
[CmdletBinding()]
param(
    [string]$Version,
    [string]$OutDir = "dist",
    [string]$Target = "x86_64-pc-windows-msvc",
    [string]$Makensis,
    [switch]$SkipBuild,
    [switch]$SkipInstaller
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest
$Root = Resolve-Path (Join-Path $PSScriptRoot "..")
Set-Location $Root

if (-not $Version) {
    # [workspace.package] version in the root Cargo.toml.
    $match = Select-String -Path "Cargo.toml" -Pattern '^\s*version\s*=\s*"([^"]+)"' | Select-Object -First 1
    if (-not $match) { throw "could not read the workspace version from Cargo.toml" }
    $Version = $match.Matches[0].Groups[1].Value
}
$Version = $Version.TrimStart("v")
if ($Version -notmatch '^(\d+)\.(\d+)\.(\d+)(-[0-9A-Za-z.-]+)?$') { throw "version '$Version' is not SemVer" }
$Numeric = "$($Matches[1]).$($Matches[2]).$($Matches[3]).0"
$Arch = ($Target -split "-")[0]
$Base = "HermesClient-$Version-windows-$Arch"
Write-Host "Packaging Hermes Client $Version ($Target)"

$TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Root "target" }
if (-not $SkipBuild) {
    $env:HERMES_REQUIRE_RESOURCES = "1"
    cargo build --release --locked -p hermes-app --target $Target
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}
$Exe = Join-Path $TargetDir "$Target/release/hermes.exe"
if (-not (Test-Path $Exe)) { throw "missing $Exe (build first or drop -SkipBuild)" }

New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = Resolve-Path $OutDir
$Stage = Join-Path $OutDir "stage"
if (Test-Path $Stage) { Remove-Item -Recurse -Force $Stage }
New-Item -ItemType Directory -Force $Stage | Out-Null
Copy-Item $Exe (Join-Path $Stage "hermes.exe")
Copy-Item "LICENSE" (Join-Path $Stage "LICENSE.txt")
Copy-Item "NOTICE" (Join-Path $Stage "NOTICE.txt")

# Portable zip: same files + portable.txt. Data lives next to hermes.exe (data\, config\, cache\)
# like every other install; portable.txt only tells the updater to swap hermes.exe in place.
$PortableDir = Join-Path $OutDir "portable"
if (Test-Path $PortableDir) { Remove-Item -Recurse -Force $PortableDir }
Copy-Item -Recurse $Stage $PortableDir
Set-Content -Encoding utf8 -Path (Join-Path $PortableDir "portable.txt") -Value @(
    "Hermes Client portable mode.",
    "Your data is stored next to hermes.exe (folders data, config and cache; hermes.toml remembers the location).",
    "Updates replace hermes.exe in place (Settings > About & updates)."
)
$Zip = Join-Path $OutDir "$Base-portable.zip"
if (Test-Path $Zip) { Remove-Item -Force $Zip }
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory($PortableDir, $Zip, [System.IO.Compression.CompressionLevel]::Optimal, $false)
Remove-Item -Recurse -Force $PortableDir
Write-Host "portable: $Zip"

if (-not $SkipInstaller) {
    if (-not $Makensis) {
        $cmd = Get-Command makensis -ErrorAction SilentlyContinue
        if ($cmd) {
            $Makensis = $cmd.Source
        } else {
            foreach ($candidate in @("${env:ProgramFiles(x86)}\NSIS\makensis.exe", "$env:ProgramFiles\NSIS\makensis.exe")) {
                if (Test-Path $candidate) { $Makensis = $candidate; break }
            }
        }
    }
    if (-not $Makensis) { throw "makensis not found: install NSIS 3 (winget install NSIS.NSIS) or pass -Makensis" }
    $Setup = Join-Path $OutDir "$Base-setup.exe"
    # Absolute script path: makensis changes into the script's folder, and some NSIS versions then
    # resolve a relative ${__FILEDIR__} (used for the icon) against it a second time.
    $Nsi = Join-Path $Root "packaging\windows\hermes.nsi"
    & $Makensis /V2 "/DVERSION=$Version" "/DVERSION_NUMERIC=$Numeric" "/DSOURCE_DIR=$Stage" "/DOUTFILE=$Setup" $Nsi
    if ($LASTEXITCODE -ne 0) { throw "makensis failed" }
    Write-Host "installer: $Setup"
}

Remove-Item -Recurse -Force $Stage
Get-ChildItem $OutDir -File -Filter "$Base*" | ForEach-Object {
    $hash = (Get-FileHash -Algorithm SHA256 $_.FullName).Hash.ToLowerInvariant()
    Write-Host ("{0}  {1}  ({2:N0} bytes)" -f $hash, $_.Name, $_.Length)
}

# Rebuilds hermes-nio-shim.jar from src/ reproducibly (see crates/hermes-launch/README.md,
# "Writability shim").
#
#   ./build.ps1 -Jdk "C:\Program Files\Java\jdk-17"
#
# Requires a JDK 17 (javac + jar). The bytecode targets Java 8 (--release 8), the jar
# entries are written in a fixed order with a fixed timestamp and a fixed manifest (the
# link broker's Java agent attributes), so the same JDK produces the same bytes. After rebuilding, update SHIM_SHA256 in
# crates/hermes-launch/src/shim.rs with the printed hash.
param(
    [string]$Jdk = $env:JAVA_HOME
)
$ErrorActionPreference = 'Stop'

if (-not $Jdk) { throw 'Pass -Jdk <JDK 17 home> or set JAVA_HOME.' }
$javac = Join-Path $Jdk 'bin\javac.exe'
$jar = Join-Path $Jdk 'bin\jar.exe'
foreach ($tool in @($javac, $jar)) {
    if (-not (Test-Path $tool)) { throw "Missing $tool" }
}
$version = (& $javac -version 2>&1 | Out-String).Trim()
if ($version -notmatch '^javac 17\.') {
    Write-Warning "Expected javac 17.x, found '$version': the jar may differ from the committed one."
}

$here = $PSScriptRoot
$src = Join-Path $here 'src'
$out = Join-Path $here 'build'
$jarFile = Join-Path $here 'hermes-nio-shim.jar'
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force $out | Out-Null

$sources = Get-ChildItem -Recurse -Filter *.java $src | Sort-Object FullName | ForEach-Object { $_.FullName }
& $javac --release 8 -encoding UTF-8 -g:source,lines -Xlint:all -Werror -d $out @sources
if ($LASTEXITCODE -ne 0) { throw 'javac failed' }

Push-Location $out
try {
    $classes = Get-ChildItem -Recurse -Filter *.class . |
        ForEach-Object { (Resolve-Path -Relative $_.FullName).Substring(2).Replace('\', '/') } |
        Sort-Object -CaseSensitive
    if (Test-Path $jarFile) { Remove-Item -Force $jarFile }
    # The link broker (hermesclient.broker) is a Java agent in the same jar.
    $manifest = Join-Path $out 'MANIFEST.MF'
    [System.IO.File]::WriteAllText($manifest, "Premain-Class: hermesclient.broker.Agent`nCan-Retransform-Classes: true`n")
    & $jar '-J-Duser.timezone=UTC' --create --manifest=$manifest --date=1980-01-01T00:00:02Z --file $jarFile @classes
    if ($LASTEXITCODE -ne 0) { throw 'jar failed' }
}
finally {
    Pop-Location
}
Remove-Item -Recurse -Force $out

$hash = (Get-FileHash -Algorithm SHA256 $jarFile).Hash.ToLowerInvariant()
Write-Output "built $jarFile with $version"
Write-Output "SHA-256 $hash"

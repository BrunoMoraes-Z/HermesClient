# Builds hermes-legacyfix.jar (the launcher-owned Java agent for pre-1.6 versions) from src/.
#
#   pwsh crates/hermes-launch/java/legacyfix/build.ps1 [-Javac <path to javac>] [-Jar <path to jar>]
#
# Needs a JDK 9 - 19 (compiles with --release 7: Java 7 class files, which the ASM 4 of
# LaunchWrapper/FML 1.6 can read when it scans the classpath; the agent runs on Java 7 and later). The jar is
# committed and embedded by hermes-launch (include_bytes!); META-INF/hermes-legacyfix.sources.sha1
# records the digest of the sources it was built from, and a unit test fails when the sources
# change without rebuilding the jar.
param(
    [string]$Javac = "javac",
    [string]$Jar = "jar"
)
$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
$src = Join-Path $root "src"
$out = Join-Path $root "build"
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force (Join-Path $out "classes/META-INF") | Out-Null

# Digest of the sources: for each file (sorted by its /-separated path relative to src/):
# path, "\n", contents with CRLF normalized to LF, "\n". Mirrors legacy::fixes::sources_sha1.
$rels = [System.Collections.Generic.List[string]]::new()
Get-ChildItem -Recurse -File $src -Filter *.java | ForEach-Object { $rels.Add($_.FullName.Substring($src.Length + 1).Replace('\', '/')) }
$rels.Sort([System.StringComparer]::Ordinal)
$files = $rels | ForEach-Object { [pscustomobject]@{ Rel = $_; Full = (Join-Path $src $_) } }
$buffer = New-Object System.IO.MemoryStream
$utf8 = New-Object System.Text.UTF8Encoding($false)
foreach ($f in $files) {
    $text = [System.IO.File]::ReadAllText($f.Full, $utf8).Replace("`r`n", "`n")
    foreach ($part in @($f.Rel, "`n", $text, "`n")) {
        $bytes = $utf8.GetBytes($part)
        $buffer.Write($bytes, 0, $bytes.Length)
    }
}
$sha1 = [System.Security.Cryptography.SHA1]::Create()
$digest = -join ($sha1.ComputeHash($buffer.ToArray()) | ForEach-Object { $_.ToString("x2") })
[System.IO.File]::WriteAllText((Join-Path $out "classes/META-INF/hermes-legacyfix.sources.sha1"), "$digest`n", $utf8)

& $Javac --release 7 -encoding UTF-8 -nowarn -d (Join-Path $out "classes") ($files | ForEach-Object { $_.Full })
if ($LASTEXITCODE -ne 0) { throw "javac failed" }

$manifest = Join-Path $out "MANIFEST.MF"
[System.IO.File]::WriteAllText($manifest, "Premain-Class: dev.hermesclient.legacyfix.Agent`nAgent-Class: dev.hermesclient.legacyfix.Agent`nImplementation-Title: Hermes legacy fixes`nImplementation-Vendor: Hermes Client`n", $utf8)
$target = Join-Path $root "hermes-legacyfix.jar"
& $Jar --create --file $target --manifest $manifest -C (Join-Path $out "classes") .
if ($LASTEXITCODE -ne 0) { throw "jar failed" }
Remove-Item -Recurse -Force $out
Write-Output "built $target (sources $digest)"

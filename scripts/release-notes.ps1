<#
.SYNOPSIS
  Writes the release notes of a version from the commit subjects since the previous tag.

.DESCRIPTION
  The repository commits straight to main, so GitHub's generated notes (which list pull requests)
  come out empty. `feat`, `fix` and `perf` subjects become bullet points; other types are left out.
  The launcher shows these notes in Settings -> About (see docs/06-release.md).

.EXAMPLE
  ./scripts/release-notes.ps1 -To v1.2.0 -OutFile dist/notes.md
#>
param(
    # Tag or commit being released.
    [string]$To = "HEAD",
    # Previous release; defaults to the closest earlier tag (stable releases skip pre-releases).
    [string]$From,
    [string]$Repository = "BrunoMoraes-Z/HermesClient",
    [string]$OutFile
)

$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
# The launcher rejects a manifest with more than 64 KiB of notes; stay well below.
$maxChars = 8000

if (-not $From) {
    $describe = @("describe", "--tags", "--abbrev=0", "--match", "v*")
    if ($To -notmatch "-") { $describe += @("--exclude", "*-*") }
    $From = git @describe "$To^"
    if ($LASTEXITCODE -ne 0) { throw "no earlier release tag found before $To" }
}

$subjects = @(git log --no-merges --reverse --format=%s "$From..$To")
if ($LASTEXITCODE -ne 0) { throw "git log $From..$To failed" }

$sections = [ordered]@{ feat = "New"; fix = "Fixes"; perf = "Performance" }
$lines = [System.Collections.Generic.List[string]]::new()
foreach ($type in $sections.Keys) {
    $items = @(foreach ($s in $subjects) {
            if ($s -match "^$type(\([^)]*\))?!?:\s*(.+)$") {
                $text = $Matches[2].Trim()
                "- " + $text.Substring(0, 1).ToUpperInvariant() + $text.Substring(1)
            }
        })
    if ($items.Count -eq 0) { continue }
    $lines.Add("### $($sections[$type])")
    $lines.AddRange([string[]]$items)
    $lines.Add("")
}

$body = ($lines -join "`n")
if ($body.Length -gt $maxChars) { $body = $body.Substring(0, $body.LastIndexOf("`n", $maxChars)) + "`n" }
$notes = "$body`n**Full Changelog**: https://github.com/$Repository/compare/$From...$To`n".TrimStart("`n")

if ($OutFile) {
    $path = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutFile)
    New-Item -ItemType Directory -Force (Split-Path $path) | Out-Null
    [System.IO.File]::WriteAllText($path, $notes, [System.Text.UTF8Encoding]::new($false))
} else {
    $notes
}

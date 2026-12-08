# Hermes Client tasks. Requires only `just` and PowerShell 7 (pwsh); no just plugins.
#
#   just release            release build with the credentials from .env baked in; runnable app in ./dist
#   just release-env        same, without baked credentials; .env is copied into ./dist next to hermes.exe
#   just package            installer + portable zip (credentials from .env baked in)
#
# Pass another env file with `just env_file=path\to\file.env release`.

set windows-shell := ["pwsh", "-NoLogo", "-NoProfile", "-Command"]
set shell := ["pwsh", "-NoLogo", "-NoProfile", "-Command"]

env_file := ".env"
out_dir := "dist"

# List the recipes.
default:
    @just --list

# Debug build and run.
run:
    cargo run -p hermes-app

# Format, lint and test the workspace (what CI runs).
check:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --locked -- -D warnings
    cargo test --workspace --lib --tests --locked

# Format the workspace.
fmt:
    cargo fmt --all

# Release build with HERMES_MSA_CLIENT_ID, HERMES_MSA_SCOPE and HERMES_CURSEFORGE_API_KEY from the env file baked in; ready-to-run folder in ./dist.
release:
    @{{ import_env }}; {{ stage_dist }}; Import-HermesEnv '{{ env_file }}' -Bake; $env:HERMES_REQUIRE_RESOURCES = '1'; cargo build --release --locked -p hermes-app; if ($LASTEXITCODE) { exit $LASTEXITCODE }; Copy-HermesDist '{{ out_dir }}'

# Release build without baked credentials; ./dist gets the app plus a copy of the env file (read at startup).
release-env:
    @{{ import_env }}; {{ stage_dist }}; Import-HermesEnv '{{ env_file }}'; $env:HERMES_REQUIRE_RESOURCES = '1'; cargo build --release --locked -p hermes-app; if ($LASTEXITCODE) { exit $LASTEXITCODE }; Copy-HermesDist '{{ out_dir }}' -EnvFile '{{ env_file }}'

# Installer + portable zip in the output dir, with the credentials from the env file baked in.
package *args:
    @{{ import_env }}; Import-HermesEnv '{{ env_file }}' -Bake; ./scripts/package-windows.ps1 -OutDir '{{ out_dir }}' {{ args }}; if ($LASTEXITCODE) { exit $LASTEXITCODE }

# Portable zip only (no NSIS needed).
package-portable: (package "-SkipInstaller")

# Show which variables the env file provides (names only, never values).
env-check:
    @{{ import_env }}; Import-HermesEnv '{{ env_file }}' -Bake

# Remove build outputs.
clean:
    cargo clean
    if (Test-Path '{{ out_dir }}') { Remove-Item -Recurse -Force '{{ out_dir }}' }

# PowerShell helper shared by the recipes: reads KEY=VALUE lines literally (no `$` expansion, so
# CurseForge keys survive), skips comments and blank lines, strips optional quotes and `export`.
# With -Bake it sets HERMES_BUILD_<NAME> (compiled into the binary through option_env!), otherwise
# the plain variables. Values are never printed.
import_env := '''
function Import-HermesEnv([string]$Path, [switch]$Bake) {
    if (-not (Test-Path -LiteralPath $Path)) { Write-Warning "$Path not found: building without credentials"; return }
    $names = @()
    foreach ($line in Get-Content -LiteralPath $Path) {
        $l = $line.Trim()
        if (-not $l -or $l.StartsWith('#')) { continue }
        if ($l.StartsWith('export ')) { $l = $l.Substring(7).TrimStart() }
        $i = $l.IndexOf('=')
        if ($i -lt 1) { continue }
        $k = $l.Substring(0, $i).Trim()
        $v = $l.Substring($i + 1).Trim()
        if ($v.Length -ge 2 -and (($v[0] -eq '"' -and $v[-1] -eq '"') -or ($v[0] -eq "'" -and $v[-1] -eq "'"))) { $v = $v.Substring(1, $v.Length - 2) }
        if (-not $v) { continue }
        if ($Bake) {
            if ($k -notlike 'HERMES_*') { continue }
            $k = 'HERMES_BUILD_' + $k.Substring(7)
        }
        Set-Item -LiteralPath "Env:$k" -Value $v
        $names += $k
    }
    Write-Host ("Loaded from {0}: {1}" -f $Path, ($(if ($names) { $names -join ', ' } else { '(nothing)' })))
}
'''

# PowerShell helper: copies the release build into a ready-to-run folder. Only the app files are
# replaced; data, config, cache and hermes.toml created there by a previous run are kept.
stage_dist := '''
function Copy-HermesDist([string]$Out, [string]$EnvFile) {
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
    $exe = Join-Path $target 'release\hermes.exe'
    if (-not (Test-Path -LiteralPath $exe)) { throw "missing $exe" }
    New-Item -ItemType Directory -Force $Out | Out-Null
    try { Copy-Item -LiteralPath $exe (Join-Path $Out 'hermes.exe') -Force -ErrorAction Stop }
    catch { throw "could not replace $Out\hermes.exe (is Hermes Client running from there? close it and retry): $_" }
    Copy-Item 'LICENSE' (Join-Path $Out 'LICENSE.txt') -Force
    Copy-Item 'NOTICE' (Join-Path $Out 'NOTICE.txt') -Force
    Set-Content -Encoding utf8 -Path (Join-Path $Out 'portable.txt') -Value @(
        'Hermes Client portable mode.',
        'Your data is stored next to hermes.exe (folders data, config and cache; hermes.toml remembers the location).',
        'Updates replace hermes.exe in place (Settings > About & updates).'
    )
    if ($EnvFile) {
        if (Test-Path -LiteralPath $EnvFile) { Copy-Item -LiteralPath $EnvFile (Join-Path $Out '.env') -Force }
        else { Write-Warning "$EnvFile not found: no .env copied" }
    }
    Write-Host ("Ready to run: {0}" -f (Join-Path (Resolve-Path $Out) 'hermes.exe'))
}
'''

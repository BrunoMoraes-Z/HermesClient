# Hermes Client tasks. Requires only `just` and PowerShell 7 (pwsh); no just plugins.
#
#   just release            release build with the credentials from .env baked into the binary
#   just release-env        release build without baked credentials; .env is copied next to hermes.exe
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

# Release build of hermes.exe with HERMES_MSA_CLIENT_ID, HERMES_MSA_SCOPE and HERMES_CURSEFORGE_API_KEY from the env file baked in.
release:
    @{{ import_env }}; Import-HermesEnv '{{ env_file }}' -Bake; $env:HERMES_REQUIRE_RESOURCES = '1'; cargo build --release --locked -p hermes-app; if ($LASTEXITCODE) { exit $LASTEXITCODE }; Write-Host 'Built target\release\hermes.exe'

# Release build without baked credentials; the env file is copied next to hermes.exe (read at startup).
release-env:
    @{{ import_env }}; Import-HermesEnv '{{ env_file }}'; $env:HERMES_REQUIRE_RESOURCES = '1'; cargo build --release --locked -p hermes-app; if ($LASTEXITCODE) { exit $LASTEXITCODE }; Copy-Item '{{ env_file }}' 'target\release\.env' -Force; Write-Host 'Built target\release\hermes.exe (+ .env)'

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

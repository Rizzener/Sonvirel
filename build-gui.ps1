# Собирает GUI (Tauri 2 + React) и обновляет Sonvirel.exe в корне проекта.
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
Push-Location (Join-Path $root 'gui')
try {
    if (-not (Test-Path 'node_modules')) {
        npm ci
        if ($LASTEXITCODE -ne 0) { throw 'npm ci failed' }
    }
    npm run tauri build -- --no-bundle
    if ($LASTEXITCODE -ne 0) { throw 'Tauri build failed' }
    Copy-Item '.\src-tauri\target\release\Sonvirel.exe' (Join-Path $root 'Sonvirel.exe') -Force
    Write-Host 'Готово: Sonvirel.exe в корне проекта обновлён.'
} finally {
    Pop-Location
}

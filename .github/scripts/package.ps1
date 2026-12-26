$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '../..')
$dest = Join-Path $root 'target/package-windows-x64'
$gui = Join-Path $root 'gui/src-tauri/target/release/Sonvirel.exe'
$cli = Join-Path $root 'target/release/sonvirel.exe'

# Run the console binary only. The GUI would require an interactive session.
$version = & $cli --version
if ($LASTEXITCODE -ne 0 -or $version -notmatch '^sonvirel (\S+)$') {
    throw "Unexpected CLI version output: $version"
}
$cliVersion = $Matches[1]
$guiVersion = (Get-Content (Join-Path $root 'gui/src-tauri/tauri.conf.json') -Raw | ConvertFrom-Json).version
if ($env:GITHUB_REF_TYPE -eq 'tag' -and
    ($env:GITHUB_REF_NAME -cne "v$cliVersion" -or $guiVersion -ne $cliVersion)) {
    throw "Version mismatch: tag $env:GITHUB_REF_NAME, CLI $cliVersion, GUI $guiVersion"
}

New-Item -ItemType Directory -Force -Path $dest | Out-Null
Copy-Item -LiteralPath $gui -Destination (Join-Path $dest 'Sonvirel.exe') -Force
Copy-Item -LiteralPath $cli -Destination (Join-Path $dest 'sonvirel-cli.exe') -Force
$lines = foreach ($name in 'Sonvirel.exe', 'sonvirel-cli.exe') {
    $file = Join-Path $dest $name
    $hash = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $name"
}
# Write ASCII with LF so that sha256sum can read the manifest on Linux.
[IO.File]::WriteAllText((Join-Path $dest 'SHA256SUMS.txt'), ($lines -join "`n") + "`n", [Text.Encoding]::ASCII)
$lines

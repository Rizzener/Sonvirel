# Run from an elevated PowerShell after receiving the Microsoft-signed package.
param(
    [Parameter(Mandatory)][string]$Package,
    [string]$Kit = '10.0.26100.0',
    [switch]$VerifyOnly
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath $Package).ProviderPath
$kits = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots').KitsRoot10
$tool = Join-Path $kits "bin\$Kit\x64\signtool.exe"
$devcon = Join-Path $kits "Tools\$Kit\x64\devcon.exe"
$cat = Join-Path $root 'SonvirelMic.cat'
$inf = Join-Path $root 'SonvirelMic.inf'
$sys = Join-Path $root 'SonvirelMic.sys'
foreach ($file in @($tool, $cat, $inf, $sys)) {
    if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing $file" }
}
foreach ($file in @($sys, $inf)) {
    & $tool verify /kp /c $cat $file
    if ($LASTEXITCODE -ne 0) { throw "Kernel signature check failed for $file. No device created." }
}
$signature = Get-AuthenticodeSignature -LiteralPath $cat
if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation(,|$)') {
    throw 'Expected a Microsoft-signed catalog. No device created.'
}
if ($VerifyOnly) { return }
$principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
if (!$principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Installation requires elevated PowerShell.'
}
$id = 'Root\SonvirelMic'
$existing = Get-CimInstance Win32_PnPEntity | Where-Object { $_.HardwareID -contains $id }
if ($existing) { throw 'SonvirelMic already exists. Update the existing device instead.' }
& $devcon install $inf $id
if ($LASTEXITCODE -eq 1) { Write-Warning 'Windows requires a restart.' }
elseif ($LASTEXITCODE -ne 0) { throw "DevCon failed ($LASTEXITCODE). Check Device Manager before retrying." }

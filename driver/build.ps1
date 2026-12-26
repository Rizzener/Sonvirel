# Build an unsigned amd64 driver package with the installed VS compiler and WDK.
param([string]$Kit = '10.0.26100.0')
$ErrorActionPreference = 'Stop'
$kits = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots').KitsRoot10
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$vs) { throw 'Install Visual Studio Build Tools with x64 C++ support.' }
$vc = Get-ChildItem "$vs\VC\Tools\MSVC" -Directory | Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
$bin = "$($vc.FullName)\bin\Hostx64\x64"
$inc = "$kits\Include\$Kit"
$km = "$kits\Lib\$Kit\km\x64"
$wdf = "$kits\Lib\wdf\kmdf\x64\1.31"
$build = New-Item -ItemType Directory -Force "$PSScriptRoot\..\target\driver"
$pkg = New-Item -ItemType Directory -Force "$($build.FullName)\package"
function Invoke-BuildTool($tool, [string[]]$arguments) {
    & $tool @arguments
    if ($LASTEXITCODE -ne 0) { throw "$tool failed ($LASTEXITCODE)" }
}
Push-Location $build.FullName
try {
    $test = @('/nologo','/std:c++17','/W4','/WX','/O2','/MT',"$PSScriptRoot\tests.cpp",
        '/Fe:fifo-tests.exe','/link',"/libpath:$($vc.FullName)\lib\x64",
        "/libpath:$kits\Lib\$Kit\ucrt\x64", "/libpath:$kits\Lib\$Kit\um\x64")
    Invoke-BuildTool "$bin\cl.exe" $test
    Invoke-BuildTool "$($build.FullName)\fifo-tests.exe" @()
    Write-Output 'FIFO tests passed.'
    $cpp = @(Get-ChildItem "$PSScriptRoot\portcls\*.cpp" | ForEach-Object FullName) + "$PSScriptRoot\transport.cpp"
    $flags = @('/nologo','/c','/kernel','/O2','/Z7','/GS','/Zp8','/Gy','/GR-','/Gz','/W3','/Zl','/guard:cf',
        '/D_AMD64_', '/DAMD64', '/D_WIN64','/DWINNT=1','/D_WIN32_WINNT=0x0A00',
        '/DNTDDI_VERSION=0x0A000008','/DUNICODE','/D_UNICODE','/D_USE_WAVERT_',
        '/D_USE_IPortClsRuntimePower','/D_NEW_DELETE_OPERATORS_','/DPC_IMPLEMENTATION',
        '/DKMDF_VERSION_MAJOR=1','/DKMDF_VERSION_MINOR=31',
        "/I$inc\km","/I$inc\shared","/I$inc\km\crt","/I$kits\Include\wdf\kmdf\1.31",
        "/I$PSScriptRoot\portcls","/I$($vc.FullName)\include")
    Invoke-BuildTool "$bin\cl.exe" ($flags + $cpp)
    $objects = $cpp | ForEach-Object { [IO.Path]::GetFileNameWithoutExtension($_) + '.obj' }
    $link = @('/nologo','/driver','/kernel','/subsystem:native,10.00','/entry:FxDriverEntry',
        '/debug:full','/pdb:SonvirelMic.pdb','/pdbaltpath:SonvirelMic.pdb',
        '/machine:x64','/nodefaultlib','/opt:ref','/opt:icf','/incremental:no','/integritycheck',
        '/dynamicbase','/nxcompat','/guard:cf','/align:4096','/release','/manifest:no',
        "/out:$($pkg.FullName)\SonvirelMic.sys","/libpath:$km","/libpath:$wdf",
        'ntoskrnl.lib','hal.lib','wmilib.lib','BufferOverflowFastFailK.lib','portcls.lib',
        'stdunk.lib','ks.lib','libcntpr.lib','wdfldr.lib','wdfdriverentry.lib')
    Invoke-BuildTool "$bin\link.exe" ($link + $objects)
    Copy-Item -LiteralPath "$PSScriptRoot\SonvirelMic.inf" -Destination $pkg.FullName -Force
    Invoke-BuildTool "$kits\Tools\$Kit\x64\infverif.exe" @('/w',"$($pkg.FullName)\SonvirelMic.inf")
    Invoke-BuildTool "$kits\bin\$Kit\x86\Inf2Cat.exe" @("/driver:$($pkg.FullName)",'/os:10_VB_X64,10_CO_X64,10_GE_X64')
    Invoke-BuildTool "$env:SystemRoot\System32\makecab.exe" @('/F', "$PSScriptRoot\submission.ddf")
    Write-Output "Unsigned driver package: $($pkg.FullName)"
    Write-Output "Unsigned submission CAB: $($build.FullName)\SonvirelMic.cab"
} finally {
    Pop-Location
}

# Builds the release archives from a built accela.exe, then installs them both ways, runs what
# was installed, and uninstalls: the installer and the zip with its script.
#
#   scripts\windows-package-test.ps1 target\release\accela.exe
param([Parameter(Mandatory)] [string] $Exe)
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')
$dir = Join-Path $env:LOCALAPPDATA 'Programs\accela'
$menu = 'HKCU:\Software\Classes\Directory\Background\shell\accela\command'

function Check($what, $ok) {
    if (-not $ok) { throw "failed: $what" }
    Write-Host "ok: $what"
}
function Check-Installed($how) {
    Check "$how puts accela.exe and conpty.dll in place" ((Test-Path "$dir\accela.exe") -and (Test-Path "$dir\conpty.dll"))
    $p = Start-Process "$dir\accela.exe" -ArgumentList '--version' -Wait -PassThru
    Check "what $how installed runs" ($p.ExitCode -eq 0)
    Check "$how adds the folder menu" ((Get-ItemProperty -LiteralPath $menu).'(default)' -like '*accela.exe" -d "%V\."')
    Check "$how adds PATH" ([Environment]::GetEnvironmentVariable('Path', 'User') -like "*$dir*")
}
function Check-Gone($how) {
    # Inno's uninstaller hands over to a copy of itself and returns at once.
    $end = (Get-Date).AddSeconds(30)
    while ((Test-Path "$dir\accela.exe") -and (Get-Date) -lt $end) { Start-Sleep -Milliseconds 200 }
    Check "$how removes the program" (-not (Test-Path "$dir\accela.exe"))
    Check "$how removes the folder menu" (-not (Test-Path -LiteralPath $menu))
    Check "$how removes PATH" ([Environment]::GetEnvironmentVariable('Path', 'User') -notlike "*$dir*")
}

scripts\package-windows.ps1 x86_64-pc-windows-msvc $Exe
$setup = @(Get-Item dist\*-setup.exe)
Check 'the installer was built' ($setup.Count -eq 1)
$p = Start-Process $setup[0] -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/TASKS="contextmenu,path"' -Wait -PassThru
Check 'the installer succeeds' ($p.ExitCode -eq 0)
Check-Installed 'the installer'
Start-Process "$dir\unins000.exe" -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES' -Wait
Check-Gone 'the uninstaller'

$unpacked = Join-Path $env:TEMP "accela-zip-$PID"
Expand-Archive (Get-Item dist\*.zip) $unpacked
$install = (Get-Item "$unpacked\*\install.cmd").FullName
cmd /c "`"$install`""
Check 'install.cmd succeeds' ($LASTEXITCODE -eq 0)
Check-Installed 'install.cmd'
cmd /c "`"$install`" -Uninstall"
Check-Gone 'install.cmd -Uninstall'
Remove-Item $unpacked -Recurse -Force

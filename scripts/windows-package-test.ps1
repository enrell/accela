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

# What "Restart to update" does: the installer waits for accela to leave, then opens it again.
# A process that takes a while to end stands for the accela that is leaving.
$leaving = Start-Process pwsh -ArgumentList '-NoProfile', '-Command', 'Start-Sleep 20' -PassThru
$state = Join-Path $env:TEMP "accela-update-$PID"
New-Item -ItemType Directory -Force $state | Out-Null
$env:ACCELA_STATE_DIR = $state
$env:ACCELA_CONFIG = Join-Path $state 'config'
$env:ACCELA_INSTANCE = "update-$PID"
$p = Start-Process $setup[0] -PassThru -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-',
    "/WAITPID=$($leaving.Id)", '/RELAUNCH=1'
# Asked for now, or the exit code is lost.
$null = $p.Handle
Check 'the update finishes' ($p.WaitForExit(120000))
Check 'the update waited for accela to leave' $leaving.HasExited
Check 'the update succeeds' ($p.ExitCode -eq 0)
$end = (Get-Date).AddSeconds(30)
do {
    Start-Sleep -Milliseconds 200
    $running = @(Get-Process accela -ErrorAction SilentlyContinue | Where-Object Path -eq "$dir\accela.exe")
} while (-not $running -and (Get-Date) -lt $end)
Check 'the update opens accela again' ($running.Count -ge 1)
$running | Stop-Process
$running | Wait-Process -Timeout 15
Remove-Item Env:ACCELA_STATE_DIR, Env:ACCELA_CONFIG, Env:ACCELA_INSTANCE
Remove-Item $state -Recurse -Force -ErrorAction SilentlyContinue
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

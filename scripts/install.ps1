# Install accela for the current user on Windows: no administrator needed.
#
#   scripts\install.ps1                build an optimized binary and install it
#   install.cmd                        in an unpacked release: install the files next to it
#                                      (a plain .ps1 is refused by Windows' default policy)
#   ... -Uninstall                     remove what this script installs (not your config)
#
# Adds a Start Menu entry, "Open in accela" to the folder menu, and accela to PATH.
param([switch] $Uninstall)
$ErrorActionPreference = 'Stop'
$dir = Join-Path $env:LOCALAPPDATA 'Programs\accela'
$link = Join-Path ([Environment]::GetFolderPath('Programs')) 'accela.lnk'
# Folder icons, the background of an open folder, and drives.
$menus = 'Directory', 'Directory\Background', 'Drive' | ForEach-Object { "HKCU:\Software\Classes\$_\shell\accela" }

function Set-UserPath([scriptblock] $change) {
    # Read and write the raw value: going through the API would expand %VARIABLES% for good.
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    $raw = [string] $key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
    $parts = @(& $change @($raw -split ';' | Where-Object { $_ -and $_.TrimEnd('\') -ne $dir }))
    $new = $parts -join ';'
    if ($new -ne $raw) {
        $key.SetValue('Path', $new, 'ExpandString')
        # Tells Explorer, so new programs see it without signing out.
        [Environment]::SetEnvironmentVariable('accela_refresh', $null, 'User')
    }
    $key.Close()
}

if ($Uninstall) {
    Get-Process accela -ErrorAction SilentlyContinue | Where-Object Path -like "$dir\*" | Stop-Process
    Remove-Item $link, $dir -Recurse -Force -ErrorAction SilentlyContinue
    $menus | ForEach-Object { Remove-Item -LiteralPath $_ -Recurse -Force -ErrorAction SilentlyContinue }
    Set-UserPath { param($p) $p }
    Write-Host "removed accela from $dir"
    return
}

$files = $PSScriptRoot
if (-not (Test-Path (Join-Path $files 'accela.exe'))) {
    Push-Location (Join-Path $PSScriptRoot '..')
    try {
        cargo build --release --locked -p accela
        if ($LASTEXITCODE) { throw 'the build failed' }
        $files = Join-Path $PWD 'target\package'
        New-Item -ItemType Directory -Force $files | Out-Null
        Copy-Item target\release\accela.exe $files -Force
        # Microsoft's current console host: images, colors and keys that older Windows
        # versions drop. accela works without it, so a failed download is not fatal.
        $arch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' }
        try {
            & scripts\fetch-conpty.ps1 target\conpty
            Copy-Item "target\conpty\$arch\*" $files -Force
        } catch { Write-Warning "ConPTY: $_" }
    } finally { Pop-Location }
}
New-Item -ItemType Directory -Force $dir | Out-Null
foreach ($f in 'accela.exe', 'conpty.dll', 'OpenConsole.exe') {
    $from = Join-Path $files $f
    if (-not (Test-Path $from)) { continue }
    $to = Join-Path $dir $f
    # A running program can't be overwritten, but it can be renamed.
    if (Test-Path $to) { Move-Item $to "$to.old" -Force -ErrorAction SilentlyContinue }
    Copy-Item $from $to -Force
    Remove-Item "$to.old" -Force -ErrorAction SilentlyContinue
}
$exe = Join-Path $dir 'accela.exe'

$shell = New-Object -ComObject WScript.Shell
$s = $shell.CreateShortcut($link)
$s.TargetPath = $exe
$s.WorkingDirectory = $env:USERPROFILE
$s.Description = 'Fast GPU terminal'
$s.Save()

foreach ($menu in $menus) {
    # %V is the folder; the dot keeps "C:\" from escaping the closing quote.
    New-Item -Path "$menu\command" -Force | Out-Null
    Set-ItemProperty -LiteralPath $menu -Name '(default)' -Value 'Open in accela'
    Set-ItemProperty -LiteralPath $menu -Name 'Icon' -Value "`"$exe`""
    Set-ItemProperty -LiteralPath "$menu\command" -Name '(default)' -Value "`"$exe`" -d `"%V\.`""
}
Set-UserPath { param($p) $p + $dir }
Write-Host "installed accela in $dir"

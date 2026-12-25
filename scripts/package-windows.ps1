# Package a built accela.exe in dist\: a portable .zip and, if Inno Setup is installed, an
# installer.
#
#   scripts\package-windows.ps1 x86_64-pc-windows-msvc target\release\accela.exe
param(
    [Parameter(Mandatory)] [string] $Target,
    [Parameter(Mandatory)] [string] $Exe
)
$ErrorActionPreference = 'Stop'
$Exe = (Resolve-Path $Exe).Path
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $arch = if ($Target -like 'aarch64-*') { 'arm64' } else { 'x64' }
    $workspace = (Get-Content Cargo.toml -Raw) -split '\[workspace.package\]' | Select-Object -Last 1
    $version = [regex]::Match($workspace, '(?m)^version = "(.*)"').Groups[1].Value
    $name = "accela-v$version-$Target"
    $files = Join-Path $PWD "target\package\$name"
    Remove-Item $files -Recurse -Force -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force $files, "$files\licenses", dist | Out-Null

    Copy-Item $Exe "$files\accela.exe"
    scripts\fetch-conpty.ps1 target\conpty
    Copy-Item "target\conpty\$arch\*" $files
    Copy-Item target\conpty\LICENSE-ConPTY.txt "$files\licenses\"
    Copy-Item crates\accela\assets\fonts\*.txt "$files\licenses\"
    Copy-Item crates\accela\assets\icons\LICENSE "$files\licenses\icons.txt"
    Copy-Item third_party\gpui\LICENSE-APACHE "$files\licenses\LICENSE-APACHE.gpui"
    Copy-Item README.md, LICENSE $files

    # The installer has its own uninstaller; the script is for the zip.
    $iscc = Get-Command iscc -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source
    if (-not $iscc) { $iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" }
    if (Test-Path $iscc) {
        & $iscc /Qp "/DVersion=$version" "/DArch=$arch" "/DFiles=$files" /Odist packaging\windows\accela.iss
        if ($LASTEXITCODE) { throw 'Inno Setup failed' }
    } else {
        Write-Warning 'Inno Setup 6 not found: no installer'
    }
    Copy-Item scripts\install.ps1, scripts\install.cmd $files
    Compress-Archive $files "dist\$name.zip" -Force
    Get-ChildItem dist
} finally { Pop-Location }

# Fetch Microsoft's redistributable ConPTY, which accela prefers over the one in Windows.
#
#   scripts\fetch-conpty.ps1 <dir>
#
# Writes <dir>\x64\ and <dir>\arm64\, each with conpty.dll and OpenConsole.exe, and
# <dir>\LICENSE-ConPTY.txt (MIT; it has to travel with the binaries). Put the two files of the
# right architecture next to accela.exe. Works in Windows PowerShell 5.1 and PowerShell 7.
#
# Keep in step with fetch-conpty.sh, which says why this version.
param([Parameter(Mandatory)][string]$Dir)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue' # the progress bar slows 5.1's downloads down a lot

$package = 'microsoft.windows.console.conpty'
$version = '1.25.261218001'
$sha256 = '86e2d70f26646b6d717471d31d3c66651de9c2d96fd3e893a798e1682c9054ed'

Add-Type -AssemblyName System.IO.Compression.FileSystem
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
# .NET resolves relative paths against the process's directory, not PowerShell's.
$Dir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Dir)
$zip = [IO.Path]::GetTempFileName()
try {
    Invoke-WebRequest -UseBasicParsing -OutFile $zip -Uri "https://api.nuget.org/v3-flatcontainer/$package/$version/$package.$version.nupkg"
    if ((Get-FileHash -Algorithm SHA256 $zip).Hash -ne $sha256) { throw 'hash mismatch, nothing written' }
    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        foreach ($arch in 'x64', 'arm64') {
            $target = Join-Path $Dir $arch
            New-Item -ItemType Directory -Force $target | Out-Null
            foreach ($name in "runtimes/win-$arch/native/conpty.dll", "build/native/runtimes/$arch/OpenConsole.exe") {
                $entry = $archive.GetEntry($name)
                if (-not $entry) { throw "$name is not in the package" }
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $target $entry.Name), $true)
            }
        }
    } finally {
        $archive.Dispose()
    }
} finally {
    Remove-Item $zip
}
Set-Content -Encoding Ascii (Join-Path $Dir 'LICENSE-ConPTY.txt') @'
Copyright (c) Microsoft Corporation. All rights reserved.

MIT License

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED *AS IS*, WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
'@
Write-Output "ConPTY $version -> $Dir"

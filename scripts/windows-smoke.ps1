# Runs the real app on a real Windows desktop and checks that it works: a window opens, the
# shell inside runs a command, a second launch opens a tab in the same process, idling costs
# nothing, and it closes cleanly. Saves screenshots for a person to look at.
param(
    [Parameter(Mandatory)] [string] $Exe,
    [string] $Out = 'smoke'
)
$ErrorActionPreference = 'Stop'
$Exe = (Resolve-Path $Exe).Path
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$home_ = Join-Path $env:TEMP "accela-smoke-$PID"
New-Item -ItemType Directory -Force $home_ | Out-Null
$env:ACCELA_STATE_DIR = $home_
$env:ACCELA_CONFIG = Join-Path $home_ 'config'
$env:ACCELA_INSTANCE = "smoke-$PID"
Set-Content $env:ACCELA_CONFIG "cursor_blink = false`nconfirm_close = false"

Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class Native {
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
}
'@
[Native]::SetProcessDPIAware() | Out-Null

function Save-Screen($name) {
    # Also in the log, small, for whoever can read logs but not download artifacts.
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
    $bmp.Save((Join-Path $Out "$name.png"))
    $jpeg = New-Object IO.MemoryStream
    $bmp.Save($jpeg, [System.Drawing.Imaging.ImageFormat]::Jpeg)
    Write-Host "SCREEN $name $([Convert]::ToBase64String($jpeg.ToArray()))"
    $g.Dispose(); $bmp.Dispose()
}
# Why it died, when it did: how it left, what it said, and what Windows noted.
function Show-Evidence {
    $app.Refresh()
    Write-Host "accela $($app.Id): exited $($app.HasExited), code $(if ($app.HasExited) { '0x{0:x8}' -f $app.ExitCode })"
    Get-Content (Join-Path $Out 'stderr.txt') -ErrorAction SilentlyContinue | Write-Host
    Get-Content (Join-Path $home_ 'crash.log') -ErrorAction SilentlyContinue | Write-Host
    Start-Sleep 3
    Get-WinEvent -FilterHashtable @{ LogName = 'Application'; StartTime = $started } -ErrorAction SilentlyContinue |
        Where-Object Message -match 'accela' | ForEach-Object { Write-Host "$($_.ProviderName) $($_.Id): $($_.Message)" }
}
function Wait-For($what, $seconds, [scriptblock] $cond) {
    $end = (Get-Date).AddSeconds($seconds)
    while (-not (& $cond)) {
        if ((Get-Date) -gt $end) { Save-Screen 'failure'; Show-Evidence; throw "timed out waiting for $what" }
        Start-Sleep -Milliseconds 100
    }
    Write-Host "ok: $what"
}
function Send-Keys($keys) {
    [Native]::SetForegroundWindow($app.MainWindowHandle) | Out-Null
    Start-Sleep -Milliseconds 200
    [System.Windows.Forms.SendKeys]::SendWait($keys)
}

# The runner's own console must not be in the way of the keyboard.
(New-Object -ComObject Shell.Application).MinimizeAll()
$env:RUST_BACKTRACE = '1'
$started = Get-Date
$app = Start-Process $Exe -PassThru -RedirectStandardError (Join-Path $Out 'stderr.txt')
# Asked for now, or the exit code is lost.
$null = $app.Handle
try {
    Wait-For 'a window' 30 { $app.Refresh(); if ($app.HasExited) { throw "exited with $($app.ExitCode)" }; $app.MainWindowHandle -ne 0 }
    Wait-For 'the shell' 30 { Get-CimInstance Win32_Process -Filter "ParentProcessId=$($app.Id)" | Where-Object Name -match 'pwsh|powershell|cmd' }
    Start-Sleep 4
    Save-Screen '1-start'

    # Typed into the window, run by the shell, observed from outside.
    $proof = Join-Path $home_ 'proof.txt'
    # SendKeys reads some characters as keys: `~` (as in RUNNER~1) is Enter.
    $typed = $proof -replace '[+^%~(){}\[\]]', '{$0}'
    Send-Keys "echo hello > `"$typed`"{ENTER}"
    Wait-For 'typing to reach the shell' 20 { Test-Path $proof }

    Set-Clipboard -Value 'before accela copied'
    Send-Keys '^+%a'
    Send-Keys '^+c'
    Wait-For 'Ctrl+Shift+C copies the selected terminal text' 10 {
        (Get-Clipboard -Raw) -like '*echo hello*'
    }

    # A second launch hands over to the first and leaves.
    $second = Start-Process $Exe -PassThru -ArgumentList '-d', 'C:\Windows' -RedirectStandardError (Join-Path $Out 'second.txt')
    try {
        Wait-For 'the second launch to leave' 15 { $second.HasExited }
    } catch {
        $second.Refresh()
        Write-Host "second launch: window $($second.MainWindowHandle), cpu $($second.TotalProcessorTime), threads $($second.Threads.Count)"
        Get-Content (Join-Path $Out 'second.txt') | Write-Host
        Get-Process accela | Format-Table Id, MainWindowHandle, StartTime, CPU | Out-String | Write-Host
        $second.Kill()
        throw
    }
    Wait-For 'its tab' 15 { @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($app.Id)" | Where-Object Name -match 'pwsh|powershell|cmd').Count -ge 2 }
    Start-Sleep 3
    Save-Screen '2-two-tabs'

    Send-Keys '^+p'
    Start-Sleep 1
    Save-Screen '3-palette'
    Send-Keys '{ESC}'

    # Idle means idle.
    Start-Sleep 2
    $app.Refresh(); $before = $app.TotalProcessorTime.TotalMilliseconds
    Start-Sleep 5
    $app.Refresh(); $cpu = ($app.TotalProcessorTime.TotalMilliseconds - $before) / 5000 * 100
    $mb = [math]::Round($app.WorkingSet64 / 1MB)
    Write-Host ("idle: {0:n2}% of a core, {1} MB working set, {2} MB private" -f $cpu, $mb, [math]::Round($app.PrivateMemorySize64 / 1MB))
    if ($cpu -gt 2) { throw "an idle window used $cpu% of a core" }

    # WM_CLOSE, what the close button and Alt+F4 send.
    [Native]::PostMessage($app.MainWindowHandle, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    Wait-For 'a clean exit' 15 { $app.HasExited }
    # (session-admin.json when run as administrator, as on CI.)
    $saved = @(Get-ChildItem $home_ -Filter 'session*.json')
    if (-not $saved) { throw 'the session was not saved' }
    Write-Host "ok: session saved in $($saved.Name)"
} finally {
    if (-not $app.HasExited) { $app.Kill() }
    Get-Content (Join-Path $Out 'stderr.txt') -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force $home_ -ErrorAction SilentlyContinue
}

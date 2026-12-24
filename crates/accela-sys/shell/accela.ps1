# accela shell integration for PowerShell 7 and Windows PowerShell 5.1: prompt and command marks
# (OSC 133), working directory (OSC 7) and window title (OSC 2). Everything it defines starts
# with __accela.
#
# accela passes the text of this file to a script block after the user's profile has run, which
# works under any execution policy ("Restricted" is the default on Windows clients, and it
# refuses script files). To use it in a session accela didn't start, add to $PROFILE:
#
#   . ([scriptblock]::Create([IO.File]::ReadAllText('<path of this file>')))
#
# Keep this file ASCII and free of syntax newer than 5.1.

# Constrained Language Mode doesn't allow the .NET calls below, and there is no way around it.
if ($env:TERM_PROGRAM -ne 'accela' -or $ExecutionContext.SessionState.LanguageMode -ne 'FullLanguage' -or
    -not $Host.UI.SupportsVirtualTerminal -or (Test-Path variable:global:__accela)) { return }

$global:__accela = @{
    Prompt   = $null # the user's prompt function
    Wrapper  = $null # ours
    ReadLine = $function:PSConsoleHostReadLine # PSReadLine's, if it is loaded
    Ran      = $false
    History  = -1
    Pwd      = ''
    Marks    = $true
}

# Scripts for other terminals that mark prompts no matter where they run.
if ("$function:prompt" -match '133;[AD]') { $global:__accela.Marks = $false }

# What goes before the prompt. $ok is the $? of the last command.
function global:__accela_precmd([bool]$ok) {
    Set-StrictMode -Off
    $s = $global:__accela
    $esc = [string][char]27
    $bel = [string][char]7
    $out = ''
    if ($s.History -lt 0) {
        # The command line that loaded us is in the history as if it had been typed.
        Get-History | Where-Object { $_.CommandLine -like '*accela.ps1*' } | ForEach-Object { Clear-History -Id $_.Id }
    }
    if (-not $s.ReadLine) {
        # Without PSReadLine there is no telling when a command starts, only that one ran.
        $last = Get-History -Count 1
        $id = if ($last) { $last.Id } else { 0 }
        $s.Ran = $s.History -ge 0 -and $id -ne $s.History
        $s.History = $id
    } else { $s.History = 0 }
    $new = $s.Ran
    if ($s.Ran) {
        $s.Ran = $false
        $code = 0
        if (-not $ok) {
            # $LASTEXITCODE belongs to the last native program, which may have run long ago: it
            # only counts if the failure isn't an error of PowerShell's own.
            $e = if ($global:Error.Count) { $global:Error[0] }
            if ($e -isnot [Management.Automation.ErrorRecord]) { $e = $e.ErrorRecord }
            $last = Get-History -Count 1
            $own = $last -and $e.InvocationInfo.HistoryId -eq $last.Id -and
                "$($e.FullyQualifiedErrorId)" -notlike 'ProgramExitedWithNonZeroCode*'
            $code = if ($global:LASTEXITCODE -and -not $own) { $global:LASTEXITCODE } else { 1 }
        }
        if ($s.Marks) { $out += "$esc]133;D;$code$bel" }
    }
    # The registry and other providers have locations too, but those aren't directories.
    $location = $ExecutionContext.SessionState.Path.CurrentLocation
    if ($location.Provider.Name -eq 'FileSystem') { $dir = $location.ProviderPath } else { $dir = $s.Pwd }
    if ($dir -and $dir -cne $s.Pwd) {
        $s.Pwd = $dir
        $new = $true
        $path = $dir
        if ([IO.Path]::DirectorySeparatorChar -eq '\') { $path = $path.Replace('\', '/') }
        if (-not $path.StartsWith('/')) { $path = '/' + $path }
        $path = [Uri]::EscapeDataString($path).Replace('%2F', '/').Replace('%3A', ':')
        $out += "$esc]7;file://$([Environment]::MachineName)$path$bel"
    }
    if ($new -and -not $env:ACCELA_NO_TITLE) {
        $title = $location.Path
        if ($location.Provider.Name -eq 'FileSystem') {
            $title = $dir
            $sep = [string][IO.Path]::DirectorySeparatorChar
            if ($HOME -and ($dir + $sep).StartsWith($HOME + $sep)) { $title = '~' + $dir.Substring($HOME.Length) }
        }
        $out += "$esc]2;$($title -replace '[\x00-\x1f\x7f]', ' ')$bel"
    }
    if ($s.Marks) { $out += "$esc]133;A$bel" }
    if ($out) { [Console]::Write($out) }
}

# What goes between the end of the line editor and the command.
function global:__accela_preexec([string]$line) {
    Set-StrictMode -Off
    $s = $global:__accela
    $esc = [string][char]27
    $bel = [string][char]7
    $out = ''
    $s.Ran = $true
    if (-not $env:ACCELA_NO_TITLE) {
        $title = ($line.Trim() -split '\r?\n')[0] -replace '[\x00-\x1f\x7f]', ' '
        if ($title.Length -gt 200) { $title = $title.Substring(0, 200) }
        $out = "$esc]2;$title$bel"
    }
    if ($s.Marks) {
        $arg = ''
        if ($line.Length -le 4000) {
            # Never truncated: re-running half a command could be worse than not knowing it.
            $arg = ';cmdline_url=' + [Uri]::EscapeDataString($line)
            if ($arg.Length -gt 4013) { $arg = '' }
        }
        $out += "$esc]133;C$arg$bel"
    }
    [Console]::Write($out)
}

# Put our prompt around whatever the prompt is now.
function global:__accela_wrap {
    $s = $global:__accela
    if ($s.Wrapper -and [object]::ReferenceEquals($function:prompt, $s.Wrapper)) { return }
    $s.Prompt = $function:prompt
    function global:prompt {
        $__accela_ok = $?
        try { __accela_precmd $__accela_ok } catch { $global:Error.RemoveAt(0) }
        # Prompts look at $? too. This sets it back without leaving a trace in $Error.
        if (-not $__accela_ok) { Write-Error 'x' -ErrorAction Ignore }
        $__accela_text = & $global:__accela.Prompt
        # As the host does: the last object is the prompt, and none at all means "PS>".
        $__accela_text = [string]@($__accela_text)[-1]
        if (-not $__accela_text) { $__accela_text = 'PS>' }
        if ($global:__accela.Marks) { $__accela_text += "$([char]27)]133;B$([char]7)" }
        $__accela_text
    }
    $s.Wrapper = $function:prompt
}
__accela_wrap

if ($global:__accela.ReadLine) {
    function global:PSConsoleHostReadLine {
        # The first statement, because PSReadLine wants the $? of the last command.
        $__accela_line = & $global:__accela.ReadLine
        try {
            if ("$__accela_line".Trim()) { __accela_preexec $__accela_line }
            # Someone may have defined a new prompt function in the meantime.
            __accela_wrap
        } catch { $global:Error.RemoveAt(0) }
        $__accela_line
    }
}

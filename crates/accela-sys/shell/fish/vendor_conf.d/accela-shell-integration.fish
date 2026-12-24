# accela shell integration for fish: prompt and command marks (OSC 133) and working directory
# (OSC 7). Everything it defines starts with __accela_. fish sets the window title itself.
#
# fish finds this file because accela puts its directory in XDG_DATA_DIRS. fish >= 4 already
# does nearly all of this; there, only the end of the prompt (133;B) is missing.

# Undo that first: programs and nested shells get the variable as the user has it.
begin
    set -l ours (string replace -r '/fish/vendor_conf\.d/[^/]*$' '' -- (status filename))
    set -l dirs (string split : -- $XDG_DATA_DIRS)
    if set -l i (contains -i -- $ours $dirs)
        if set -q ACCELA_DATA_DIRS
            # It wasn't set, and this is the default value. Whoever has added something to our
            # directory in the meantime would have added it to these.
            set dirs[$i] $ACCELA_DATA_DIRS
        else
            set -e dirs[$i]
        end
        if test "$dirs" = "$ACCELA_DATA_DIRS"
            set -e XDG_DATA_DIRS
        else
            set -gx XDG_DATA_DIRS (string join : -- $dirs)
        end
    end
    set -e ACCELA_DATA_DIRS
    for dir in $ours/fish/vendor_{completions,functions,conf}.d
        for var in __fish_vendor_{completions,functions,conf}dirs fish_{function,complete}_path
            if set -l i (contains -i -- $dir $$var)
                set -e "$var"[$i]
            end
        end
    end
end

if status is-interactive; and test "$TERM_PROGRAM" = accela; and not functions -q __accela_wrap
    set -g __accela_native (string match -qr '^([4-9]|\d\d)' -- $version; and echo 1; or echo 0)

    # Marks go inside the prompt, so that repaints repeat them. The prompt is only wrapped
    # while it is on screen: a command that looks at fish_prompt (`functions`, `funcsave`,
    # `fish_config`, a virtualenv's `activate`) finds the user's own.
    function __accela_wrap --on-event fish_prompt
        functions -q __accela_fish_prompt; and return
        # fish reloads functions/fish_prompt.fish when it is edited, but not once a function
        # has been redefined by hand, as done here. So do that part too.
        if set -q __accela_file[1]
            set -l now (path mtime -- $__accela_file[1] 2>/dev/null)
            if test -n "$now" -a "$now" != "$__accela_file[2]"
                set __accela_file[2] $now
                source $__accela_file[1]
            end
        else if functions -q fish_prompt; and builtin -q path
            set -l file (functions --details fish_prompt)
            if string match -q '*/functions/fish_prompt.fish' -- $file
                set -g __accela_file $file (path mtime -- $file 2>/dev/null)
            end
        end
        functions -q fish_prompt; or return
        functions -c fish_prompt __accela_fish_prompt
        function fish_prompt
            # Captured first, while $status and $pipestatus are still those of the command, and
            # as lines, which is what fish does with the output of a prompt.
            set -l lines (__accela_fish_prompt $argv)
            test $__accela_native = 1; or printf '\e]133;A\a'
            printf %s $lines[1]
            set -q lines[2]; and printf '\n%s' $lines[2..]
            printf '\e]133;B\a'
        end
    end

    function __accela_unwrap --on-event fish_preexec
        functions -q __accela_fish_prompt; or return
        functions -e fish_prompt
        functions -c __accela_fish_prompt fish_prompt
        functions -e __accela_fish_prompt
    end

    if test $__accela_native = 0
        function __accela_preexec --on-event fish_preexec
            set -l line (string escape --style=url -- $argv[1])
            # Never truncated: re-running half a command could be worse than not knowing it.
            if test -n "$line" -a (string length -- "$line") -le 4000
                printf '\e]133;C;cmdline_url=%s\a' $line
            else
                printf '\e]133;C\a'
            end
        end

        function __accela_postexec --on-event fish_postexec
            printf '\e]133;D;%s\a' $status
        end

        function __accela_pwd --on-variable PWD
            status is-command-substitution; and return
            printf '\e]7;file://%s%s\a' $hostname (string escape --style=url -- $PWD)
        end

        # fish 3 reports the directory to a few terminals it knows by name.
        function __accela_first --on-event fish_prompt
            functions -e __accela_first
            if functions -q __update_cwd_osc
                functions -e __accela_pwd
            else
                __accela_pwd
            end
        end
    end
end

# accela shell integration for fish: prompt and command marks (OSC 133) and working directory
# (OSC 7). Everything it defines starts with __accela_. fish sets the window title itself.
#
# fish finds this file because accela puts its directory in XDG_DATA_DIRS. fish >= 4 sends all
# of this by itself, so there the only thing to do is to put that variable back.
#
# There is no mark for the end of the prompt (133;B), as in fish >= 4. It would have to be
# printed by fish_prompt, and there is no way to wrap that function and put it back later that
# `functions --details` doesn't notice; tide, for one, needs it to find its own file. The
# command line, which is what the mark is for, comes with 133;C in any case.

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

if status is-interactive; and test "$TERM_PROGRAM" = accela
    and string match -qr '^[1-3]\.' -- $version; and not functions -q __accela_preexec
    # fish_posterror and fish_cancel are the other two ways to a new prompt.
    function __accela_prompt --on-event fish_prompt --on-event fish_posterror --on-event fish_cancel
        printf '\e]133;A\a'
    end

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

    # fish 3 reports the directory to a few terminals it knows by name. Whether it takes this
    # one for such a terminal is only known at the first prompt.
    function __accela_first --on-event fish_prompt
        functions -e __accela_first
        if functions -q __update_cwd_osc
            functions -e __accela_pwd
        else
            __accela_pwd
        end
    end
end

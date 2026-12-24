# accela shell integration for zsh: prompt and command marks (OSC 133), working directory
# (OSC 7) and window title (OSC 2). Everything it defines starts with __accela_.
#
# Loaded by the .zshenv next to it. It can also be sourced by hand from ~/.zshrc, for shells
# accela didn't start. Nothing runs, and nothing is printed, before the first prompt: by then
# the user's files are done, and prompts that draw early (powerlevel10k) aren't disturbed.

[[ -o interactive && "${TERM_PROGRAM-}" == accela && "${TERM-}" != dumb ]] || return 0
(( ! ${+functions[__accela_init]} )) || return 0

typeset -g __accela_pwd=
typeset -gi __accela_ran=0 __accela_marks=1
typeset -ga precmd_functions __accela_periodic
precmd_functions+=(__accela_init)
# See __accela_init. zsh reads PERIOD before it calls the precmd hooks.
(( ${PERIOD:-0} > 0 )) || typeset -g PERIOD=1

# The first precmd. The hooks of ~/.zshrc come after this one, and prompt themes assign PS1 in
# theirs. `periodic` is what zsh runs next, still before drawing the prompt, so borrow it once
# to come last at the first prompt too.
__accela_init() {
    builtin emulate -L zsh -o no_aliases -o no_warn_create_global
    precmd_functions=(__accela_done ${precmd_functions:#__accela_init} __accela_precmd)
    preexec_functions=(__accela_preexec $preexec_functions)
    if [[ "$PERIOD" == 1 ]]; then
        # Ours, so the user's own hooks aren't due.
        __accela_periodic=($periodic_functions) periodic_functions=(__accela_first)
    else
        periodic_functions+=(__accela_first)
    fi
    # Scripts for other terminals that mark prompts no matter where they run, and
    # powerlevel10k when it is told to do so.
    if [[ -n "${ITERM_SHELL_INTEGRATION_INSTALLED-}" || "$PS1" == *$'\e]133;'* ]] ||
        (( ${+functions[__wezterm_semantic_precmd]} )) ||
        [[ "${POWERLEVEL9K_TERM_SHELL_INTEGRATION-}" == (true|1) ]]; then
        __accela_marks=0
    fi
}

__accela_first() {
    builtin emulate -L zsh -o no_aliases -o no_warn_create_global
    periodic_functions=($__accela_periodic ${periodic_functions:#__accela_first})
    (( $#periodic_functions )) || builtin unset periodic_functions
    [[ "$PERIOD" != 1 ]] || builtin unset PERIOD
    builtin unset __accela_periodic
    __accela_precmd
}

# Percent-encode $1 into REPLY, byte by byte.
__accela_encode() {
    builtin emulate -L zsh -o no_aliases -o extended_glob -o no_multibyte
    builtin local MATCH MBEGIN MEND
    REPLY=${1//(#m)[^a-zA-Z0-9\/._~-]/%${(l:2::0:)$(( [##16] #MATCH ))}}
}

# Write to the terminal even if a shell-wide redirection is in place.
__accela_put() {
    if [[ -t 1 ]]; then
        builtin print -rn -- "$1"
    elif [[ -t 2 ]]; then
        builtin print -rnu2 -- "$1"
    fi
}

# The first precmd hook, so that what other hooks print isn't taken for output.
__accela_done() {
    builtin local -i s=$?
    builtin emulate -L zsh -o no_aliases
    # Plugins also call the hooks from widgets, in the middle of a prompt.
    if (( __accela_ran == 1 )) && ! builtin zle; then
        __accela_ran=2
        (( ! __accela_marks )) || __accela_put $'\e]133;D;'$s$'\a'
    fi
}

# The last precmd hook.
__accela_precmd() {
    builtin local -i percent=0
    [[ ! -o prompt_percent ]] || percent=1
    builtin emulate -L zsh -o no_aliases -o no_warn_create_global -o extended_glob
    builtin local REPLY out= a=$'%{\e]133;A\a%}' b=$'%{\e]133;B\a%}' ps=
    if ! builtin zle; then
        if [[ "$PWD" != "$__accela_pwd" ]]; then
            __accela_pwd=$PWD __accela_ran=2
            __accela_encode "$PWD"
            out=$'\e]7;file://'$HOST$REPLY$'\a'
        fi
        if (( __accela_ran == 2 )); then
            __accela_ran=0 ps=$PWD
            [[ -z "$HOME" || "$PWD/" != "$HOME"/* ]] || ps="~${PWD#"$HOME"}"
            __accela_titled || out+=$'\e]2;'${ps//[[:cntrl:]]/ }$'\a'
        fi
        [[ -z "$out" ]] || __accela_put "$out"
    fi
    (( __accela_marks )) || return 0
    if (( percent )); then
        # In the prompt itself, so that redraws repeat them. Themes build a new prompt every
        # time; others only prepend to it.
        if [[ "$PS1" != "$a"*"$b" ]]; then
            ps=${${PS1//"$a"}//"$b"}
            # A lone % at the end is literal, but not with something after it.
            [[ "${(M)ps%%%#}" != (%%)#% ]] || ps+=%
            PS1=$a$ps$b
        fi
        # Someone was added after us: too late for this prompt, but not for the next.
        [[ "$precmd_functions[-1]" == __accela_precmd ]] ||
            precmd_functions=(${precmd_functions:#__accela_precmd} __accela_precmd)
    elif ! builtin zle; then
        # There is no way to tell zsh that part of the prompt has no width.
        __accela_put "${${a#%\{}%\%\}}"
    fi
}

# Whether something else sets the window title, or the user doesn't want one.
__accela_titled() {
    [[ -n "${ACCELA_NO_TITLE-}" || "${DISABLE_AUTO_TITLE-}" == true ]] || (( ${+functions[omz_termsupport_precmd]} ))
}

# The first preexec hook: what the others print is output. $1 is the line as typed.
__accela_preexec() {
    builtin emulate -L zsh -o no_aliases -o no_warn_create_global
    builtin local REPLY out= line=
    if [[ -n "$1" ]] && ! __accela_titled; then
        line=${${1%%$'\n'*}[1,200]}
        out=$'\e]2;'${line//[[:cntrl:]]/ }$'\a' line=
    fi
    if (( __accela_marks )); then
        # While commands run, PS1 is what the user made it.
        PS1=${${PS1//$'%{\e]133;A\a%}'}//$'%{\e]133;B\a%}'}
        if [[ -n "$1" ]] && (( $#1 <= 4000 )); then
            # Never truncated: re-running half a command could be worse than not knowing it.
            __accela_encode "$1"
            (( $#REPLY > 4000 )) || line=";cmdline_url=$REPLY"
        fi
        out+=$'\e]133;C'$line$'\a'
    fi
    __accela_ran=1
    [[ -z "$out" ]] || __accela_put "$out"
}

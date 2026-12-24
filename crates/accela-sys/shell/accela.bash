# accela shell integration for bash >= 4.4: prompt and command marks (OSC 133), working
# directory (OSC 7) and window title (OSC 2). Everything it defines starts with __accela_.
#
# accela starts bash in one of two ways, told apart by ACCELA_BASH_INJECT:
#
#   rc     bash --rcfile THIS. bash itself still runs the system-wide bashrc its packager
#          compiled in (Debian, Arch), and only ~/.bashrc is replaced, so that is all this
#          file has to run.
#   login  bash --posix --login with ENV=THIS. Login shells ignore --rcfile, and posix mode is
#          the only one in which they read a file of our choice. It is still a real login
#          shell: `shopt login_shell`, `logout` and ~/.bash_logout work.
#
# It can also be sourced by hand at the end of ~/.bashrc, for shells accela didn't start.

__accela_old=1
if ((BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 404)); then __accela_old=; fi

if [[ -z $__accela_old && ${TERM_PROGRAM-} == accela && $- == *i* && ${TERM-} != dumb ]]; then
    # Percent-encode $1 into __accela_r. No fork: one substitution per distinct character.
    __accela_encode() {
        builtin local LC_ALL=C # bytes, not characters
        builtin local s="${1//%/%25}" rest c h
        rest=${s//[a-zA-Z0-9%\/._~-]/}
        while [[ $rest ]]; do
            c=${rest:0:1} rest=${rest//"${rest:0:1}"/}
            builtin printf -v h %d "'$c"
            builtin printf -v h %%%02X "$((h & 255))"
            s=${s//"$c"/$h}
        done
        __accela_r=$s
    }

    # Expanded by PS0, right before a command runs. $1 is the output of `history 1`.
    __accela_exec() {
        builtin local - num title line= __accela_r
        builtin set +eufvxCET
        if [[ ${HISTTIMEFORMAT@a} != *r* || -z ${HISTTIMEFORMAT-} ]]; then
            line=${1#"${1%%[0-9]*}"} # "  42* command", where the star is optional
            num=${line%%[!0-9]*}
            line=${line#"$num"?}
            line=${line#?}
            # The history number tells whether the entry is the line just typed. When it isn't,
            # the line was left out of the history: harmless if it can only be a duplicate,
            # and otherwise something we don't know and must not make up.
            if [[ $num != "${__accela_h-}" ]]; then
                case ${HISTIGNORE:+ignorespace}:${HISTCONTROL-} in
                    *ignorespace* | *ignoreboth*) line= ;;
                    *ignoredups*) ((num == __accela_h - 1)) || line= ;;
                    *) line= ;;
                esac
            fi
        fi
        if [[ $line && -z ${ACCELA_NO_TITLE-} ]]; then
            title=${line%%$'\n'*}
            title=${title:0:200}
            builtin printf '\e]2;%s\a' "${title//[[:cntrl:]]/ }"
        fi
        if [[ $line && ${#line} -le 4000 ]]; then
            __accela_encode "$line"
            # Never truncated: re-running half a command could be worse than not knowing it.
            [[ ${#__accela_r} -le 4000 ]] && line=";cmdline_url=$__accela_r" || line=
        else
            line=
        fi
        builtin printf '\e]133;C%s\a' "$line"
    }

    # The last PROMPT_COMMAND.
    __accela_prompt() {
        # Option changes stay in this function; hidden so `set -x` sessions see one line of us.
        {
            builtin local s="$?" - out= new= __accela_r
            builtin set +aeufvxCET
        } 2>/dev/null
        [[ -z ${__accela_s-} ]] || s=$__accela_s __accela_s=
        # b also remembers, as the prompt is drawn, the number the next history entry will have.
        builtin local a='${__accela_a-}' b='${__accela_b:+${__accela_b:$((__accela_h=HISTCMD,0))}}'
        builtin local a2='\[\e]133;A\a\]' b2='\[\e]133;B\a\]' ps0="$__accela_ps0" ps02='\e]133;C\a' n='\#' x
        if ! builtin shopt -q promptvars; then
            # Prompts can't run code: fall back to plain marks and bash's command counter.
            x=$a a=$a2 a2=$x x=$b b=$b2 b2=$x x=$ps0 ps0=$ps02 ps02=$x n=${n@P}
            [[ $n == "${__accela_n-$n}" ]] || __accela_ran=1
            __accela_n=$n
        fi
        if [[ ${__accela_ran-} == 1 ]]; then
            __accela_ran=0 new=1
            [[ -z $__accela_marks ]] || out=$'\e]133;D;'$s$'\a'
        fi
        if [[ $PWD != "${__accela_pwd-}" ]]; then
            __accela_pwd=$PWD new=1 n=$PWD
            if [[ $OSTYPE == msys || $OSTYPE == cygwin ]]; then
                # accela is a Windows program and needs the Windows path.
                case $PWD in
                    /[a-zA-Z] | /[a-zA-Z]/*) n=/${PWD:1:1}:${PWD:2} ;;
                    *) n=/$(builtin pwd -W 2>/dev/null || cygpath -m "$PWD") ;;
                esac
                [[ $n != /?: ]] || n+=/
            fi
            __accela_encode "$n"
            out+=$'\e]7;file://'${HOSTNAME-}$__accela_r$'\a'
        fi
        if [[ $new && -z ${ACCELA_NO_TITLE-} ]]; then
            n=$PWD
            [[ -z ${HOME-} || $n/ != "$HOME"/* ]] || n='~'${n#"$HOME"}
            out+=$'\e]2;'${n//[[:cntrl:]]/ }$'\a'
        fi
        # stderr is where bash itself writes PS0 and PS1.
        [[ -z $out ]] || builtin printf %s "$out" >&2
        if [[ $__accela_first ]]; then
            # bash-preexec installs itself at the first prompt, before us, and then takes us for
            # the first command. Its own last step puts that right.
            __accela_first=
            if builtin declare -F __bp_interactive_mode >/dev/null; then __bp_interactive_mode force; fi
        fi
        [[ $__accela_marks ]] || builtin return 0
        # Frameworks assign a new PS1 at every prompt, `activate` scripts prepend to it.
        if [[ ${PS1-} != "$a"*"$b" && ${PS1@a} != *r* ]]; then
            for x in "$a" "$b" "$a2" "$b2"; do PS1=${PS1//"$x"/}; done
            PS1=$a$PS1$b
        fi
        if [[ ${PS0-} != "$ps0"* && ${PS0@a} != *r* ]]; then
            PS0=${PS0//"$ps02"/}
            PS0=$ps0${PS0//"$ps0"/}
        fi
        builtin return 0 # bash restores $?; anything else would end a `set -e` session
    }

    # bash < 5.1 has a single PROMPT_COMMAND string: this goes before the user's own commands,
    # which change $?.
    __accela_save() {
        __accela_s=$?
        [[ $- == *e* ]] || builtin return "$__accela_s"
    }

    # $1: what to leave in $?; $2: `trap -p DEBUG`, which functions can't see.
    __accela_install() {
        builtin local - i v="$((BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1]))"
        builtin set +aeufvxCET
        [[ "${PROMPT_COMMAND[*]-}" != *__accela_prompt* && ${PROMPT_COMMAND@a} != *r* ]] || builtin return "$1"

        # The markers live in variables that aren't exported, so a PS1 or PS0 that is exported
        # does nothing in other shells.
        __accela_a=$'\001\e]133;A\a\002' __accela_b=$'\001\e]133;B\a\002'
        __accela_ran=0 __accela_first=1 __accela_marks=1
        # Scripts for other terminals that mark prompts no matter where they run.
        if [[ ${ITERM_SHELL_INTEGRATION_INSTALLED-} || ${PS1-} == *'133;'* ]] ||
            builtin declare -F __wezterm_semantic_precmd >/dev/null; then
            __accela_marks=
        fi

        # The assignment inside the arithmetic is what makes the prompt after a command
        # different from the one after an empty line. It expands to nothing, and so does the
        # whole thing in a shell without the variables.
        #
        # The subshell stays even where bash 5.3 could do without: DEBUG traps, and with them
        # everything built on bash-preexec, would take our commands for the user's.
        __accela_ps0='${__accela_a:+${__accela_a:$((__accela_ran=1,0)):0}$({ __accela_exec "'
        ((v < 503)) && __accela_ps0+='$(HISTTIMEFORMAT= builtin history 1)' ||
            __accela_ps0+='${ HISTTIMEFORMAT= builtin history 1; }'
        __accela_ps0+='"; } 2>/dev/null)}'

        if ((v >= 501)); then
            # As its own array element, and never the first: `$PROMPT_COMMAND` is still what the
            # user set, `PROMPT_COMMAND=x` replaces only that, and every element sees the $? and
            # PIPESTATUS of the command.
            [[ ${PROMPT_COMMAND+x} ]] || PROMPT_COMMAND=("")
            PROMPT_COMMAND+=(__accela_prompt)
        else
            i=${PROMPT_COMMAND-}
            PROMPT_COMMAND=${i:+__accela_save$'\n'$i$'\n'}__accela_prompt
            # A nested bash wouldn't have the functions.
            builtin export -n PROMPT_COMMAND
        fi

        # A DEBUG trap would also fire for our PROMPT_COMMAND, after the user's last one. The
        # classic "time the last command" recipe breaks on that, so hide us from the trap.
        if [[ ${2-} == "trap -- "* ]]; then
            builtin eval "i=(${2#trap -- })"
            builtin trap -- 'case ${FUNCNAME[0]-}/$BASH_COMMAND in __accela_* | */__accela_*) ;; *) '"$i"$'\n;; esac' DEBUG
        fi
        builtin return "$1"
    }
else
    __accela_install() {
        builtin return "$1"
    }
fi

# From here on everything runs at the top level, never in a function: `declare` in the user's
# files must create globals.
case ${ACCELA_BASH_INJECT-} in
    rc)
        builtin unset ACCELA_BASH_INJECT
        if [[ -r ~/.bashrc ]]; then . ~/.bashrc; fi
        ;;
    login)
        builtin unset ACCELA_BASH_INJECT
        builtin set +o posix
        builtin shopt -u inherit_errexit 2>/dev/null # left behind by posix mode
        if [[ ${ACCELA_BASH_ENV+x} ]]; then
            builtin export ENV="$ACCELA_BASH_ENV"
            builtin unset ACCELA_BASH_ENV
        else
            builtin unset ENV
        fi
        # Posix mode has other defaults for these; an exported value is the user's choice.
        # (Older versions don't know @a, but only complain if they get to evaluate it.)
        if [[ ${HISTFILE-} == ~/.sh_history && ($__accela_old || ${HISTFILE@a} != *x*) ]]; then
            HISTFILE=~/.bash_history
        fi
        if [[ ${MAILCHECK-} == 600 && ($__accela_old || ${MAILCHECK@a} != *x*) ]]; then MAILCHECK=60; fi
        if [[ -r /etc/profile ]]; then . /etc/profile; fi
        if [[ -r ~/.bash_profile ]]; then
            . ~/.bash_profile
        elif [[ -r ~/.bash_login ]]; then
            . ~/.bash_login
        elif [[ -r ~/.profile ]]; then
            . ~/.profile
        fi
        ;;
esac

# One command on purpose: a DEBUG trap set by the user's files is already active.
__accela_install "$?" "$(builtin trap -p DEBUG)"

# accela starts zsh with ZDOTDIR pointing here. Put the user's value back, run their .zshenv as
# zsh would have, and hook the integration to the first prompt: .zprofile, .zshrc and .zlogin
# are then read by zsh itself from the right place.
#
# Aliases may already exist (from /etc/zshenv), hence the quotes around command names.

if [[ -n "${ACCELA_ZDOTDIR+x}" ]]; then
    # It was exported when accela started.
    'builtin' 'export' ZDOTDIR="$ACCELA_ZDOTDIR"
    'builtin' 'unset' 'ACCELA_ZDOTDIR'
else
    'builtin' 'unset' 'ZDOTDIR'
fi

{
    # Like zsh: unreadable files and directories are skipped in silence, and an empty ZDOTDIR
    # means "/".
    'builtin' 'typeset' __accela_file="${ZDOTDIR-$HOME}/.zshenv"
    [[ ! -r "$__accela_file" ]] || 'builtin' 'source' '--' "$__accela_file"
} always {
    # `always` keeps the exit status and works even if the user's file has an error.
    if [[ -o 'interactive' && "${TERM_PROGRAM-}" == 'accela' && "${TERM-}" != 'dumb' ]]; then
        __accela_file="${${(%):-%x}:A:h}/accela.zsh"
        # In a function, to have the file parsed with aliases off and leave the options alone.
        [[ ! -r "$__accela_file" ]] || () {
            'builtin' 'emulate' '-L' 'zsh' '-o' 'no_aliases'
            'builtin' 'source' '--' "$1"
        } "$__accela_file"
    fi
    'builtin' 'unset' '__accela_file'
}

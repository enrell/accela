# Runs inside a WSL distribution as `wsl.exe -d X --exec /bin/sh -c THIS accela 'C:\...'`, to
# start the user's login shell with integration. wsl.exe gives it the same environment and the
# same directory as the shell it would have started, with $SHELL from the password database.
#
# Whatever goes wrong here ends in the last lines, a plain login shell. The text travels in a
# Windows command line, so there are no double quotes and no backslashes in it: with an empty
# IFS and no globbing, unquoted expansions are safe.
IFS=
set -f
__accela_s=${SHELL:-/bin/sh}
[ -x $__accela_s ] || __accela_s=/bin/sh
__accela_d=$(wslpath -u $1 2>/dev/null)
case $__accela_d in
*['$`:']* | '') ;;
/*)
    case ${__accela_s##*/} in
    bash)
        if [ -r $__accela_d/accela.bash ]; then
            [ -z ${ENV+x} ] || export ACCELA_BASH_ENV=$ENV
            export ACCELA_BASH_INJECT=login ENV=$__accela_d/accela.bash
            exec $__accela_s --posix --login
        fi
        ;;
    zsh)
        if [ -r $__accela_d/zsh/.zshenv ] && ! grep -qs '^[^#]*ZDOTDIR' /etc/zshenv /etc/zsh/zshenv; then
            [ -z ${ZDOTDIR+x} ] || export ACCELA_ZDOTDIR=$ZDOTDIR
            export ZDOTDIR=$__accela_d/zsh
            exec $__accela_s -l
        fi
        ;;
    fish)
        if [ -d $__accela_d/fish ]; then
            case $XDG_DATA_DIRS in
            '') export ACCELA_DATA_DIRS=/usr/local/share:/usr/share XDG_DATA_DIRS=$__accela_d ;;
            *) export XDG_DATA_DIRS=$__accela_d:$XDG_DATA_DIRS ;;
            esac
            exec $__accela_s -l
        fi
        ;;
    esac
    ;;
esac
case ${__accela_s##*/} in
elvish | xonsh) exec $__accela_s ;;
*) exec $__accela_s -l ;;
esac

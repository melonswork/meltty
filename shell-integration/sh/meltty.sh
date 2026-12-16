# meltty: startup shim for sh (automatic shell integration).
#
# meltty starts sh with ENV pointing here, which an interactive sh reads
# after the profile files (/etc/profile and ~/.profile in a login shell).
# It puts the directories meltty appended to PATH (those of its icat and
# imgcat) back at the end when a profile file set PATH outright, as
# Debian's /etc/profile does, then puts your own ENV back and reads it.
# sh has no hooks for prompt marks, so that is all it does. Do not source
# this file yourself.

_meltty_rest=${MELTTY_PATH_APPEND-}
while [ -n "$_meltty_rest" ]; do
    _meltty_dir=${_meltty_rest%%:*}
    case $_meltty_rest in
        *:*) _meltty_rest=${_meltty_rest#*:} ;;
        *) _meltty_rest= ;;
    esac
    case ":$PATH:" in
        *":$_meltty_dir:"*) ;;
        *) [ -z "$_meltty_dir" ] || PATH=${PATH:+$PATH:}$_meltty_dir ;;
    esac
done
export PATH
unset MELTTY_PATH_APPEND _meltty_rest _meltty_dir

if [ -n "${MELTTY_SH_ENV+set}" ]; then
    ENV=$MELTTY_SH_ENV
    export ENV
    unset MELTTY_SH_ENV
    if [ -r "$ENV" ]; then
        . "$ENV"
    fi
else
    unset ENV
fi

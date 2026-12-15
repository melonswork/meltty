# meltty: zsh startup shim (automatic shell integration).
#
# meltty starts zsh with ZDOTDIR pointing at this directory, so zsh reads
# this file first. It puts the user's ZDOTDIR back (zsh looks it up again
# for every later startup file, so .zprofile, .zshrc and .zlogin are the
# user's own), runs the user's .zshenv, then loads the integration in
# interactive shells. Do not source this file yourself: source
# meltty-integration.zsh instead.

if [[ -n "${MELTTY_ZSH_ZDOTDIR+set}" ]]; then
    'builtin' 'export' ZDOTDIR="$MELTTY_ZSH_ZDOTDIR"
    'builtin' 'unset' 'MELTTY_ZSH_ZDOTDIR'
else
    'builtin' 'unset' 'ZDOTDIR'
fi

{
    # An unset ZDOTDIR means the home directory, as in zsh itself.
    'builtin' 'typeset' _meltty_rc="${ZDOTDIR-$HOME}/.zshenv"
    [[ ! -r "$_meltty_rc" || -d "$_meltty_rc" ]] || 'builtin' 'source' '--' "$_meltty_rc"
} always {
    if [[ -o 'interactive' ]]; then
        # The directory of this file: %x is the file being sourced.
        'builtin' 'typeset' _meltty_rc="${${(%):-%x}:A:h}/meltty-integration.zsh"
        [[ ! -r "$_meltty_rc" ]] || 'builtin' 'source' '--' "$_meltty_rc"
    fi
    'builtin' 'unset' '_meltty_rc'
}

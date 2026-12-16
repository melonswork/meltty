# meltty shell integration for zsh.
#
# Marks prompts, command lines and command output (OSC 133 A, B, C and D
# with the exit status) and reports the working directory (OSC 7), so
# meltty can jump between prompts, select a command's output, mark failed
# commands, notify when a long command finishes and open new panes in the
# same directory. Ctrl-U (what Cmd+Backspace sends) deletes to the start of
# the line, as in bash and fish, unless .zshrc binds it.
#
# meltty loads it automatically (terminal.shell_integration). To use it
# elsewhere, for example on a remote host, source it from ~/.zshrc:
#
#     [[ "$TERM_PROGRAM" == meltty ]] && source /path/to/meltty-integration.zsh

[[ -o interactive ]] || return 0
(( ${+_meltty_hooked} )) && return 0
typeset -gi _meltty_hooked=1 _meltty_running=0
typeset -g _meltty_cwd=''
# The directories meltty appended to PATH (those of its icat and imgcat),
# put back at the end at the first prompt if a startup file dropped them.
typeset -ga _meltty_path_append=(${(s.:.)MELTTY_PATH_APPEND-})
unset MELTTY_PATH_APPEND

# Percent-encode $1 for a URL (bytes outside A-Z a-z 0-9 / . _ ~ -) into
# REPLY.
_meltty_urlencode() {
    emulate -L zsh
    local LC_ALL=C c
    REPLY=''
    for c in "${(@s::)1}"; do
        if [[ "$c" == [A-Za-z0-9/._~-] ]]; then
            REPLY+=$c
        else
            builtin printf -v c '%%%02X' $(( #c & 255 ))
            REPLY+=$c
        fi
    done
}

# First precmd hook: the exit status of the command that just ran.
_meltty_precmd_status() {
    local ret=$?
    if (( _meltty_running )); then
        _meltty_running=0
        builtin printf '\e]133;D;%d\a' "$ret"
    fi
    return ret
}

# Last precmd hook, after prompt themes ran: the directory, the prompt
# start, and the command line start at the end of PS1.
_meltty_precmd() {
    if [[ "$PWD" != "$_meltty_cwd" ]]; then
        _meltty_cwd=$PWD
        _meltty_urlencode "$PWD"
        builtin printf '\e]7;file://%s%s\a' "${HOST}" "$REPLY"
    fi
    builtin printf '\e]133;A\a'
    local mark=$'%{\e]133;B\a%}'
    [[ "$PS1" == *"$mark" ]] || PS1+=$mark
}

_meltty_preexec() {
    _meltty_running=1
    _meltty_urlencode "${1[1,2048]}"
    builtin printf '\e]133;C;cmdline_url=%s\a' "$REPLY"
}

# Cmd+Backspace sends Ctrl-U, which zsh's emacs keymap binds to
# kill-whole-line: make it delete to the start of the line like macOS
# text fields (and bash and fish), unless .zshrc bound it to something.
_meltty_bind_keys() {
    [[ "$(bindkey -M emacs '^U' 2>/dev/null)" == '"^U" kill-whole-line' ]] &&
        bindkey -M emacs '^U' backward-kill-line
}

# Run once at the first prompt, when .zshrc has added its own hooks and
# key bindings (and set PATH): move _meltty_precmd behind them.
_meltty_first_prompt() {
    precmd_functions=(${precmd_functions:#(_meltty_precmd|_meltty_first_prompt)} _meltty_precmd)
    _meltty_bind_keys
    local dir
    for dir in $_meltty_path_append; do
        (( ${path[(Ie)$dir]} )) || path+=($dir)
    done
    unset _meltty_path_append
    _meltty_precmd
}

autoload -Uz add-zsh-hook
precmd_functions=(_meltty_precmd_status ${precmd_functions:#_meltty_precmd_status} _meltty_first_prompt)
add-zsh-hook preexec _meltty_preexec

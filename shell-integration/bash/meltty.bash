# meltty shell integration for bash.
#
# Marks prompts, command lines and command output (OSC 133 A, B, C and D
# with the exit status) and reports the working directory (OSC 7), so
# meltty can jump between prompts, select a command's output, mark failed
# commands, notify when a long command finishes and open new panes in the
# same directory. Command output marks need bash 4.4 or later (PS0);
# older versions only get prompt and directory marks.
#
# meltty loads it automatically (terminal.shell_integration) by starting
# bash with --posix and ENV pointing here; this file then turns POSIX mode
# off again and reads the startup files bash would have read. To use it
# elsewhere, for example on a remote host, source it from ~/.bashrc:
#
#     [[ "$TERM_PROGRAM" == meltty ]] && source /path/to/meltty.bash

if [[ -n "${MELTTY_BASH_INJECT-}" ]]; then
    builtin set +o posix
    builtin unset POSIXLY_CORRECT
    if [[ -n "${MELTTY_BASH_ENV+set}" ]]; then
        builtin export ENV="$MELTTY_BASH_ENV"
    else
        builtin unset ENV
    fi
    _meltty_login=0
    [[ " $MELTTY_BASH_INJECT " == *" login "* ]] && _meltty_login=1
    builtin unset MELTTY_BASH_INJECT MELTTY_BASH_ENV
    # What bash reads at startup when it is not in POSIX mode.
    if (( _meltty_login )); then
        [[ -r /etc/profile ]] && builtin source /etc/profile
        for _meltty_rc in ~/.bash_profile ~/.bash_login ~/.profile; do
            if [[ -r "$_meltty_rc" ]]; then
                builtin source "$_meltty_rc"
                break
            fi
        done
    else
        # Debian, Ubuntu and Arch build bash to read this one too.
        [[ -r /etc/bash.bashrc ]] && builtin source /etc/bash.bashrc
        [[ -r ~/.bashrc ]] && builtin source ~/.bashrc
    fi
    builtin unset _meltty_login _meltty_rc
    # The directories meltty appended to PATH (those of its icat and
    # imgcat) go back at the end if a startup file set PATH outright, as
    # Debian's /etc/profile does.
    _meltty_rest=${MELTTY_PATH_APPEND-}
    while [[ -n "$_meltty_rest" ]]; do
        _meltty_dir=${_meltty_rest%%:*}
        if [[ "$_meltty_rest" == *:* ]]; then
            _meltty_rest=${_meltty_rest#*:}
        else
            _meltty_rest=''
        fi
        if [[ -n "$_meltty_dir" && ":$PATH:" != *":$_meltty_dir:"* ]]; then
            PATH=${PATH:+$PATH:}$_meltty_dir
        fi
    done
    builtin unset MELTTY_PATH_APPEND _meltty_rest _meltty_dir
fi

if [[ $- == *i* && -z "${_meltty_hooked-}" ]]; then
    _meltty_hooked=1
    _meltty_cwd=''

    # Percent-encode $1 for a URL (bytes outside A-Z a-z 0-9 / . _ ~ -)
    # into REPLY.
    _meltty_urlencode() {
        local LC_ALL=C s=$1 c n i
        REPLY=''
        for (( i = 0; i < ${#s}; i++ )); do
            c=${s:i:1}
            case $c in
                [A-Za-z0-9/._~-]) REPLY+=$c ;;
                *)
                    builtin printf -v n '%d' "'$c"
                    builtin printf -v c '%%%02X' $(( n & 255 ))
                    REPLY+=$c
                    ;;
            esac
        done
    }

    # First in PROMPT_COMMAND: the exit status of the command that ran.
    # PS0 sets _meltty_running when a command line is executed (an empty
    # one runs nothing and gets no D).
    _meltty_prompt_status() {
        local ret=$?
        if [[ -n "${_meltty_running-}" ]]; then
            _meltty_running=''
            builtin printf '\e]133;D;%d\a' "$ret"
        fi
        return $ret
    }

    # Last in PROMPT_COMMAND: the directory, the prompt start, and the
    # command line start at the end of PS1.
    _meltty_prompt() {
        if [[ "$PWD" != "$_meltty_cwd" ]]; then
            _meltty_cwd=$PWD
            _meltty_urlencode "$PWD"
            builtin printf '\e]7;file://%s%s\a' "$HOSTNAME" "$REPLY"
        fi
        builtin printf '\e]133;A\a'
        local mark='\[\e]133;B\a\]'
        [[ "$PS1" == *"$mark" ]] || PS1+=$mark
    }

    if (( BASH_VERSINFO[0] > 5 || (BASH_VERSINFO[0] == 5 && BASH_VERSINFO[1] >= 1) )) &&
        [[ "$(builtin declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]]; then
        PROMPT_COMMAND=(_meltty_prompt_status "${PROMPT_COMMAND[@]}" _meltty_prompt)
    else
        PROMPT_COMMAND="_meltty_prompt_status${PROMPT_COMMAND:+; $PROMPT_COMMAND}; _meltty_prompt"
    fi

    if (( BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4) )); then
        # The subscript is evaluated (setting the flag) and expands to
        # nothing; the command line is not known here, so C carries none.
        # PS0 is not a readline prompt: no \[ \] around the escape.
        PS0+='${_meltty_none[_meltty_running=1]+}\e]133;C\a'
    fi
fi

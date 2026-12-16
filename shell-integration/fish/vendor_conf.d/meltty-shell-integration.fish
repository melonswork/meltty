# meltty shell integration for fish.
#
# Marks prompts, command lines and command output (OSC 133 A, B, C and D
# with the exit status) and reports the working directory (OSC 7), so
# meltty can jump between prompts, select a command's output, mark failed
# commands, notify when a long command finishes and open new panes in the
# same directory. fish 4 does all of this itself, so this file only acts
# on fish 3.
#
# meltty loads it automatically (terminal.shell_integration) by adding its
# directory to XDG_DATA_DIRS, which fish searches for vendor_conf.d. To
# use it elsewhere, source it from ~/.config/fish/config.fish.

# Take meltty's directory out of XDG_DATA_DIRS again, so programs started
# from this shell do not see it.
if set -q MELTTY_SHELL_INTEGRATION_XDG_DIR
    set -l __meltty_keep
    for __meltty_dir in (string split : -- "$XDG_DATA_DIRS")
        if test "$__meltty_dir" != "$MELTTY_SHELL_INTEGRATION_XDG_DIR"
            set -a __meltty_keep $__meltty_dir
        end
    end
    if test (count $__meltty_keep) -eq 0
        set -e XDG_DATA_DIRS
    else
        set -gx XDG_DATA_DIRS (string join : -- $__meltty_keep)
    end
    set -e MELTTY_SHELL_INTEGRATION_XDG_DIR
    set -e __meltty_dir
end

# The directories meltty appended to PATH (those of its icat and imgcat)
# go back at the end at the first prompt, if config.fish dropped them.
if set -q MELTTY_PATH_APPEND
    set -g __meltty_path_append (string split -n : -- "$MELTTY_PATH_APPEND")
    set -e MELTTY_PATH_APPEND
    function __meltty_path_append --on-event fish_prompt
        functions -e __meltty_path_append
        for dir in $__meltty_path_append
            contains -- $dir $PATH; or set -gxa PATH $dir
        end
        set -e __meltty_path_append
    end
end

if status is-interactive; and not set -q __meltty_hooked; and string match -qr '^[0-3]\.' -- $version
    set -g __meltty_hooked 1
    set -g __meltty_running 0
    set -g __meltty_cwd ''

    function __meltty_preexec --on-event fish_preexec
        set -g __meltty_running 1
        printf '\e]133;C;cmdline_url=%s\a' (string escape --style=url -- (string sub -l 2048 -- "$argv"))
    end

    function __meltty_postexec --on-event fish_postexec
        set -l ret $status
        if test "$__meltty_running" = 1
            set -g __meltty_running 0
            printf '\e]133;D;%d\a' $ret
        end
    end

    function __meltty_prompt_start --on-event fish_prompt
        if test "$PWD" != "$__meltty_cwd"
            set -g __meltty_cwd $PWD
            printf '\e]7;file://%s%s\a' $hostname (string escape --style=url -- $PWD)
        end
        printf '\e]133;A\a'
        # The command line starts after the prompt: wrap the prompt
        # function once it is loaded (config.fish may define it).
        if not functions -q __meltty_original_fish_prompt; and functions -q fish_prompt
            functions --copy fish_prompt __meltty_original_fish_prompt
            function fish_prompt
                __meltty_original_fish_prompt
                printf '\e]133;B\a'
            end
        end
    end
end

# CrownOS context engine shell hook. After each command it reports the program and its
# subcommand (`cargo test`), the exit status, the duration and the directory. Arguments never
# leave the shell. A command that starts with a space, and private mode, report nothing.
# To turn it off, set `crown_context_hook_off` in config.fish.
if status is-interactive; and command -q crown-context; and not set -q crown_context_hook_off
    function __crown_context_report --on-event fish_postexec
        set -l exit_code $status
        set -q fish_private_mode; and return
        test -n "$argv[1]"; or return
        string match -q -- ' *' $argv[1]; and return
        command crown-context shell-hook --exit $exit_code --duration-ms $CMD_DURATION --cwd $PWD -- $argv[1] >/dev/null 2>&1 &
        disown 2>/dev/null
    end
end

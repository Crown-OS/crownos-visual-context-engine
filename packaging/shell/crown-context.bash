# CrownOS context engine shell hook for bash. Source it from ~/.bashrc:
#     source /usr/share/crownos/shell/crown-context.bash
# After each command it reports the program and its subcommand (`cargo test`), the exit
# status, the duration and the directory. Arguments never leave the shell. A command that
# bash keeps out of its history (a leading space with HISTCONTROL=ignorespace) reports nothing.
if [[ $- == *i* ]] && command -v crown-context >/dev/null 2>&1; then
    __crown_context_armed=
    __crown_context_started=
    __crown_context_last_number=
    __crown_context_debug() {
        [[ -n $__crown_context_armed ]] || return 0
        __crown_context_armed=
        __crown_context_started=$EPOCHREALTIME
    }
    __crown_context_prompt() {
        local exit_code=$? entry number line milliseconds
        if [[ -n $__crown_context_started ]]; then
            entry=$(HISTTIMEFORMAT= builtin history 1)
            number=${entry%%[^0-9 ]*}
            number=${number// /}
            line=${entry#*[0-9]  }
            if [[ -n $number && $number != "$__crown_context_last_number" ]]; then
                __crown_context_last_number=$number
                milliseconds=$(( (${EPOCHREALTIME/[.,]/} - ${__crown_context_started/[.,]/}) / 1000 ))
                (command crown-context shell-hook --exit "$exit_code" \
                    --duration-ms "$milliseconds" --cwd "$PWD" -- "$line" >/dev/null 2>&1 &)
            fi
            __crown_context_started=
        fi
        return $exit_code
    }
    # Runs last in PROMPT_COMMAND, so the next DEBUG trap is the user's command.
    __crown_context_arm() {
        __crown_context_armed=1
    }
    if [[ -z $(trap -p DEBUG) ]]; then
        trap '__crown_context_debug' DEBUG
        PROMPT_COMMAND="__crown_context_prompt${PROMPT_COMMAND:+;$PROMPT_COMMAND};__crown_context_arm"
    fi
fi

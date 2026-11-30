# CrownOS context engine shell hook for zsh. Source it from ~/.zshrc:
#     source /usr/share/crownos/shell/crown-context.zsh
# After each command it reports the program and its subcommand (`cargo test`), the exit
# status, the duration and the directory. Arguments never leave the shell. A command that
# starts with a space reports nothing.
if [[ -o interactive ]] && (( $+commands[crown-context] )); then
    zmodload zsh/datetime
    autoload -Uz add-zsh-hook
    typeset -g __crown_context_line= __crown_context_started=
    __crown_context_preexec() {
        [[ $1 == ' '* ]] && return
        __crown_context_line=$1
        __crown_context_started=$EPOCHREALTIME
    }
    __crown_context_precmd() {
        local exit_code=$?
        [[ -n $__crown_context_line ]] || return
        local milliseconds=$(( int((EPOCHREALTIME - __crown_context_started) * 1000) ))
        command crown-context shell-hook --exit $exit_code --duration-ms $milliseconds \
            --cwd $PWD -- $__crown_context_line >/dev/null 2>&1 &!
        __crown_context_line=
    }
    add-zsh-hook preexec __crown_context_preexec
    add-zsh-hook precmd __crown_context_precmd
fi

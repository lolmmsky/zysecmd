if [[ -n "${__ZYSECMD_INTEGRATED:-}" ]]; then
    return 0 2>/dev/null || exit 0
fi
__ZYSECMD_INTEGRATED=1

if [[ -f "$HOME/.bashrc" ]]; then
    . "$HOME/.bashrc"
fi

__zysecmd_has_run=0
__zysecmd_at_prompt=0
__zysecmd_orig_prompt_cmd=""
__zysecmd_orig_prompt_cmds=()
__zysecmd_orig_prompt_is_array=0
__zysecmd_orig_ps1="${PS1:-}"
__zysecmd_last_ps1=""

if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a "* ]]; then
    __zysecmd_orig_prompt_is_array=1
    __zysecmd_orig_prompt_cmds=("${PROMPT_COMMAND[@]}")
    unset PROMPT_COMMAND
elif [[ -n "${PROMPT_COMMAND:-}" ]]; then
    __zysecmd_orig_prompt_cmd="$PROMPT_COMMAND"
fi

__zysecmd_prompt_command() {
    local __zysecmd_ec=$?
    __zysecmd_at_prompt=0

    if (( __zysecmd_orig_prompt_is_array )); then
        local __zysecmd_fn
        for __zysecmd_fn in "${__zysecmd_orig_prompt_cmds[@]}"; do
            [[ -n "$__zysecmd_fn" ]] && eval "$__zysecmd_fn"
        done
    elif [[ -n "$__zysecmd_orig_prompt_cmd" ]]; then
        eval "$__zysecmd_orig_prompt_cmd"
    fi

    if [[ "${PS1:-}" != "$__zysecmd_last_ps1" ]]; then
        __zysecmd_orig_ps1="${PS1:-}"
    fi

    local __zysecmd_osc=""
    if (( __zysecmd_has_run )); then
        __zysecmd_osc+=$'\\[\e]133;D;'"${__zysecmd_ec}"$'\a\\]'
        __zysecmd_has_run=0
    fi
    __zysecmd_osc+=$'\\[\e]7;file://'"${HOSTNAME:-}/${PWD#/}"$'\a\\]'
    __zysecmd_osc+=$'\\[\e]133;A\a\\]'

    local __zysecmd_end=$'\\[\e]133;B\a\\]'
    PS1="${__zysecmd_osc}${__zysecmd_orig_ps1}${__zysecmd_end}"
    __zysecmd_last_ps1="$PS1"

    __zysecmd_at_prompt=1
}

__zysecmd_debug_trap() {
    local __zysecmd_cmd="${1:-}"
    if (( ! __zysecmd_at_prompt )); then
        return 0
    fi
    if [[ "$__zysecmd_cmd" == "__zysecmd_prompt_command" ]]; then
        return 0
    fi
    __zysecmd_at_prompt=0
    __zysecmd_has_run=1
    if command -v base64 >/dev/null 2>&1; then
        local __zysecmd_b64
        __zysecmd_b64=$(printf '%s' "$__zysecmd_cmd" | base64 | tr -d '\r\n')
        printf '\e]6973;cmd;%s\a\e]133;C\a' "$__zysecmd_b64"
    else
        printf '\e]133;C\a'
    fi
}

PROMPT_COMMAND=__zysecmd_prompt_command
trap '__zysecmd_debug_trap "$BASH_COMMAND"' DEBUG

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
__zysecmd_orig_debug_trap=""
__zysecmd_last_hist_idx=""
__zysecmd_last_hist_cmd=""

if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a "* ]]; then
    __zysecmd_orig_prompt_is_array=1
    __zysecmd_orig_prompt_cmds=("${PROMPT_COMMAND[@]}")
    unset PROMPT_COMMAND
elif [[ -n "${PROMPT_COMMAND:-}" ]]; then
    __zysecmd_orig_prompt_cmd="$PROMPT_COMMAND"
fi

# Capture any pre-existing DEBUG trap at top level (bash hides DEBUG traps inside functions
# unless functrace is enabled).
__zysecmd_spec=$(trap -p DEBUG 2>/dev/null)
__zysecmd_prefix="trap -- '"
__zysecmd_suffix="' DEBUG"
if [[ "$__zysecmd_spec" == "$__zysecmd_prefix"*"$__zysecmd_suffix" ]]; then
    __zysecmd_spec="${__zysecmd_spec#"$__zysecmd_prefix"}"
    __zysecmd_spec="${__zysecmd_spec%"$__zysecmd_suffix"}"
    __zysecmd_sq_esc="'\\''"
    __zysecmd_sq="'"
    __zysecmd_spec="${__zysecmd_spec//"$__zysecmd_sq_esc"/$__zysecmd_sq}"
    if [[ "$__zysecmd_spec" != *"__zysecmd_debug_trap"* ]]; then
        __zysecmd_orig_debug_trap="$__zysecmd_spec"
    fi
fi
unset __zysecmd_spec __zysecmd_prefix __zysecmd_suffix __zysecmd_sq_esc __zysecmd_sq

__zysecmd_read_hist1() {
    local __zysecmd_line
    __zysecmd_line=$(HISTTIMEFORMAT='' builtin history 1 2>/dev/null) || return 1
    if [[ "$__zysecmd_line" =~ ^[[:space:]]*([0-9]+)(\*|[[:space:]])[[:space:]](.*)$ ]]; then
        __zysecmd_hist_idx="${BASH_REMATCH[1]}"
        __zysecmd_hist_cmd="${BASH_REMATCH[3]}"
        return 0
    fi
    return 1
}

__zysecmd_prompt_command() {
    local __zysecmd_ec=$?
    __zysecmd_at_prompt=0

    if (( __zysecmd_orig_prompt_is_array )); then
        local __zysecmd_fn
        for __zysecmd_fn in "${__zysecmd_orig_prompt_cmds[@]}"; do
            if [[ -n "$__zysecmd_fn" ]]; then
                (exit "$__zysecmd_ec")
                eval "$__zysecmd_fn"
            fi
        done
    elif [[ -n "$__zysecmd_orig_prompt_cmd" ]]; then
        (exit "$__zysecmd_ec")
        eval "$__zysecmd_orig_prompt_cmd"
    fi

    if [[ "${PS1:-}" != "$__zysecmd_last_ps1" ]]; then
        __zysecmd_orig_ps1="${PS1:-}"
    fi

    # Emit dynamic OSC sequences directly (never interpolate PWD/HOSTNAME into PS1,
    # which avoids promptvars command execution and backslash expansion issues).
    if (( __zysecmd_has_run )); then
        printf '\033]133;D;%s\007' "$__zysecmd_ec"
        __zysecmd_has_run=0
    fi

    local __zysecmd_cwd="$PWD"
    if command -v cygpath >/dev/null 2>&1; then
        local __zysecmd_win_cwd
        if __zysecmd_win_cwd=$(cygpath -m "$PWD" 2>/dev/null) && [[ -n "$__zysecmd_win_cwd" ]]; then
            __zysecmd_cwd="$__zysecmd_win_cwd"
        fi
    fi
    local __zysecmd_enc_cwd="${__zysecmd_cwd#/}"
    if [[ "$__zysecmd_enc_cwd" == *[%[:space:]?#]* ]]; then
        __zysecmd_enc_cwd="${__zysecmd_enc_cwd//%/%25}"
        __zysecmd_enc_cwd="${__zysecmd_enc_cwd// /%20}"
        __zysecmd_enc_cwd="${__zysecmd_enc_cwd//#/%23}"
        __zysecmd_enc_cwd="${__zysecmd_enc_cwd//\?/%3F}"
    fi
    printf '\033]7;file://%s/%s\007' "${HOSTNAME:-}" "$__zysecmd_enc_cwd"

    local __zysecmd_start=$'\\[\e]133;A\a\\]'
    local __zysecmd_end=$'\\[\e]133;B\a\\]'
    PS1="${__zysecmd_start}${__zysecmd_orig_ps1}${__zysecmd_end}"
    __zysecmd_last_ps1="$PS1"

    local __zysecmd_hist_idx="" __zysecmd_hist_cmd=""
    if __zysecmd_read_hist1; then
        __zysecmd_last_hist_idx="$__zysecmd_hist_idx"
        __zysecmd_last_hist_cmd="$__zysecmd_hist_cmd"
    else
        __zysecmd_last_hist_idx=""
        __zysecmd_last_hist_cmd=""
    fi

    __zysecmd_at_prompt=1
}

__zysecmd_debug_trap() {
    local __zysecmd_ec=$?
    local __zysecmd_cmd="${1:-}"

    if (( __zysecmd_at_prompt )) && [[ "$__zysecmd_cmd" != "__zysecmd_prompt_command" ]]; then
        __zysecmd_at_prompt=0
        __zysecmd_has_run=1

        local __zysecmd_emit_cmd=1
        local __zysecmd_to_emit="$__zysecmd_cmd"
        local __zysecmd_hist_idx="" __zysecmd_hist_cmd=""
        if __zysecmd_read_hist1; then
            if [[ "$__zysecmd_hist_idx" != "$__zysecmd_last_hist_idx" || "$__zysecmd_hist_cmd" != "$__zysecmd_last_hist_cmd" ]]; then
                if [[ "$__zysecmd_hist_cmd" == [[:space:]]* ]]; then
                    __zysecmd_emit_cmd=0
                elif [[ -n "$__zysecmd_hist_cmd" ]]; then
                    __zysecmd_to_emit="$__zysecmd_hist_cmd"
                fi
            else
                if [[ "$__zysecmd_hist_cmd" == [[:space:]]* ]]; then
                    __zysecmd_emit_cmd=0
                else
                    # Under ignorespace/ignoreboth, leading-space commands do not advance history.
                    # Allow unchanged-index commands matching the last recorded command so ignoredups
                    # does not drop normal repeats (note: " <last>" is indistinguishable under ignoreboth).
                    case ":${HISTCONTROL:-}:" in
                        *:ignorespace:*|*:ignoreboth:*)
                            if [[ "$__zysecmd_cmd" != "$__zysecmd_last_hist_cmd" ]]; then
                                __zysecmd_emit_cmd=0
                            fi
                            ;;
                    esac
                    if (( __zysecmd_emit_cmd )) && [[ -n "$__zysecmd_hist_cmd" ]]; then
                        if [[ "$__zysecmd_hist_cmd" == "$__zysecmd_cmd" || "$__zysecmd_hist_cmd" == "$__zysecmd_cmd"[[:space:]\;\&\|]* ]]; then
                            __zysecmd_to_emit="$__zysecmd_hist_cmd"
                        fi
                    fi
                fi
            fi
        else
            case ":${HISTCONTROL:-}:" in
                *:ignorespace:*|*:ignoreboth:*)
                    __zysecmd_emit_cmd=0
                    ;;
            esac
        fi

        if (( __zysecmd_emit_cmd )) && [[ -n "$__zysecmd_to_emit" ]] && command -v base64 >/dev/null 2>&1; then
            local __zysecmd_b64
            __zysecmd_b64=$(printf '%s' "$__zysecmd_to_emit" | base64 | tr -d '\r\n')
            printf '\033]6973;cmd;%s\007\033]133;C\007' "$__zysecmd_b64"
        else
            printf '\033]133;C\007'
        fi
    fi

    if [[ -n "$__zysecmd_orig_debug_trap" ]]; then
        local BASH_COMMAND="$__zysecmd_cmd"
        (exit "$__zysecmd_ec")
        eval "$__zysecmd_orig_debug_trap"
        return $?
    fi
    return "$__zysecmd_ec"
}

PROMPT_COMMAND=__zysecmd_prompt_command
trap '__zysecmd_debug_trap "$BASH_COMMAND"' DEBUG

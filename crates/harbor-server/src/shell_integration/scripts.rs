//! Built-in shell integration scripts embedded into `harbor-server`.

/// PowerShell 5.1 and 7+ integration script (compatible with Starship, Oh My Posh, and custom `prompt`).
pub(super) const HARBOR_PS1: &str = r#"# Harbor automatic shell integration for PowerShell (5.1 & 7+).
if ($global:__HarborShellIntegrationLoaded -or $env:HARBOR_SHELL_INTEGRATION -eq '1') { return }
$global:__HarborShellIntegrationLoaded = $true
$env:HARBOR_SHELL_INTEGRATION = '1'
$global:__HarborInCommand = $false
$global:__HarborOriginalPrompt = (Get-Command prompt -CommandType Function -ErrorAction Ignore).ScriptBlock

function global:prompt {
    $__harborOk = $?
    $__harborExit = $global:LASTEXITCODE
    $__harborEsc = [char]0x1b

    if ($global:__HarborInCommand) {
        $__harborCode = if ($__harborOk) {
            0
        } elseif ($__harborExit -is [int] -and $__harborExit -ne 0) {
            $__harborExit
        } else {
            1
        }
        [Console]::Write("$__harborEsc]133;D;$__harborCode$__harborEsc\")
        $global:__HarborInCommand = $false
    }

    $__harborLoc = $executionContext.SessionState.Path.CurrentLocation
    if ($__harborLoc -and $__harborLoc.Provider -and $__harborLoc.Provider.Name -eq 'FileSystem') {
        [Console]::Write("$__harborEsc]9;9;$($__harborLoc.ProviderPath)$__harborEsc\")
    }

    [Console]::Write("$__harborEsc]133;A$__harborEsc\")

    $global:LASTEXITCODE = $__harborExit
    $__harborOut = if ($null -ne $global:__HarborOriginalPrompt) {
        & $global:__HarborOriginalPrompt
    } else {
        "PS $($executionContext.SessionState.Path.CurrentLocation)$('>' * ($nestedPromptLevel + 1)) "
    }
    $global:LASTEXITCODE = $__harborExit
    return "$__harborOut$__harborEsc]133;B$__harborEsc\"
}

if (Get-Module -Name PSReadLine -ErrorAction Ignore) {
    $__harborEnter = Get-PSReadLineKeyHandler -Key Enter -ErrorAction Ignore | Select-Object -First 1
    if ($null -ne $__harborEnter -and $__harborEnter.Function -eq 'AcceptLine') {
        Set-PSReadLineKeyHandler -Chord Enter -ScriptBlock {
            param($key, $arg)
            [Console]::Write("$([char]0x1b)]133;C$([char]0x1b)\")
            $global:__HarborInCommand = $true
            [Microsoft.PowerShell.PSConsoleReadLine]::AcceptLine($key, $arg)
        }
    }
}
"#;

/// Bash integration script shared by WSL `bash` and Windows Git Bash (`bash.exe`).
pub(super) const HARBOR_BASH: &str = r#"# Harbor automatic shell integration for Bash (WSL & Git Bash).
if [[ "${HARBOR_BASH_LOGIN:-}" == "1" ]]; then
    unset HARBOR_BASH_LOGIN
    [[ -r /etc/profile ]] && . /etc/profile
    if [[ -r "${HOME}/.bash_profile" ]]; then
        . "${HOME}/.bash_profile"
    elif [[ -r "${HOME}/.bash_login" ]]; then
        . "${HOME}/.bash_login"
    elif [[ -r "${HOME}/.profile" ]]; then
        . "${HOME}/.profile"
    fi
else
    [[ -r /etc/bash.bashrc ]] && . /etc/bash.bashrc
    [[ -r "${HOME}/.bashrc" ]] && . "${HOME}/.bashrc"
fi

[[ $- == *i* ]] || return 0
if [[ -n "${__HARBOR_SHELL_INTEGRATION_LOADED:-}" || "${HARBOR_SHELL_INTEGRATION:-}" == "1" ]]; then
    return 0
fi
__HARBOR_SHELL_INTEGRATION_LOADED=1
export HARBOR_SHELL_INTEGRATION=1

__harbor_urlencode() {
    local LC_ALL=C str="$1" len=${#1} i ch out=""
    for ((i = 0; i < len; i++)); do
        ch="${str:i:1}"
        case "$ch" in
            [a-zA-Z0-9.~_/-]) out+="$ch" ;;
            *) printf -v ch '%%%02X' "'$ch"; out+="$ch" ;;
        esac
    done
    printf '%s' "$out"
}

__harbor_prompt_start() {
    local __harbor_status=$?
    __harbor_in_prompt=1
    if [[ -n "${__harbor_in_command:-}" ]]; then
        printf '\033]133;D;%d\033\\' "$__harbor_status"
        unset __harbor_in_command
    fi
    local __harbor_host="${HOSTNAME:-localhost}"
    local __harbor_pwd
    __harbor_pwd="$(__harbor_urlencode "$PWD")"
    printf '\033]7;file://%s%s\033\\' "$__harbor_host" "$__harbor_pwd"
    printf '\033]133;A\033\\'
    return "$__harbor_status"
}

__harbor_prompt_end() {
    local __harbor_status=$?
    local __harbor_mark=$'\[\033]133;B\033\\\]'
    if [[ "${PS1:-}" != *"$__harbor_mark" ]]; then
        PS1="${PS1:-}${__harbor_mark}"
    fi
    unset __harbor_in_prompt
    return "$__harbor_status"
}

__harbor_orig_debug_trap="$(trap -p DEBUG | sed -e "s/^trap -- '\(.*\)' DEBUG$/\1/")"
__harbor_debug_handler() {
    if [[ -n "${__harbor_orig_debug_trap:-}" ]]; then
        eval "$__harbor_orig_debug_trap"
    fi
    if [[ -z "${__harbor_in_prompt:-}" && -z "${__harbor_in_command:-}" ]]; then
        case "${BASH_COMMAND:-}" in
            __harbor_prompt_start|__harbor_prompt_end) ;;
            *)
                __harbor_in_command=1
                printf '\033]133;C\033\\'
                ;;
        esac
    fi
}
trap '__harbor_debug_handler' DEBUG

if declare -p PROMPT_COMMAND 2>/dev/null | grep -q 'declare -a'; then
    PROMPT_COMMAND=("__harbor_prompt_start" "${PROMPT_COMMAND[@]}" "__harbor_prompt_end")
elif [[ -n "${PROMPT_COMMAND:-}" ]]; then
    PROMPT_COMMAND="__harbor_prompt_start; ${PROMPT_COMMAND}; __harbor_prompt_end"
else
    PROMPT_COMMAND="__harbor_prompt_start; __harbor_prompt_end"
fi
"#;

/// Zsh ZDOTDIR shim `.zshenv`.
pub(super) const ZSH_ENV: &str = r#"# Harbor automatic shell integration ZDOTDIR shim (.zshenv).
typeset -gx _HARBOR_ZDOTDIR="$ZDOTDIR"
if [[ -n "${HARBOR_ORIG_ZDOTDIR:-}" ]]; then
    typeset -gx _HARBOR_ORIG_ZDOTDIR="$HARBOR_ORIG_ZDOTDIR"
    export ZDOTDIR="$_HARBOR_ORIG_ZDOTDIR"
    unset HARBOR_ORIG_ZDOTDIR
else
    unset ZDOTDIR
fi
[[ -r "${ZDOTDIR:-$HOME}/.zshenv" ]] && . "${ZDOTDIR:-$HOME}/.zshenv"
if [[ -n "${_HARBOR_ZDOTDIR:-}" ]]; then
    export ZDOTDIR="$_HARBOR_ZDOTDIR"
fi
"#;

/// Zsh ZDOTDIR shim `.zprofile`.
pub(super) const ZSH_PROFILE: &str = r#"# Harbor automatic shell integration ZDOTDIR shim (.zprofile).
if [[ -n "${_HARBOR_ORIG_ZDOTDIR:-}" ]]; then
    export ZDOTDIR="$_HARBOR_ORIG_ZDOTDIR"
else
    unset ZDOTDIR
fi
[[ -r "${ZDOTDIR:-$HOME}/.zprofile" ]] && . "${ZDOTDIR:-$HOME}/.zprofile"
if [[ -n "${_HARBOR_ZDOTDIR:-}" ]]; then
    export ZDOTDIR="$_HARBOR_ZDOTDIR"
fi
"#;

/// Zsh ZDOTDIR shim `.zshrc`.
pub(super) const ZSH_RC: &str = r#"# Harbor automatic shell integration ZDOTDIR shim (.zshrc).
if [[ -n "${_HARBOR_ORIG_ZDOTDIR:-}" ]]; then
    export ZDOTDIR="$_HARBOR_ORIG_ZDOTDIR"
else
    unset ZDOTDIR
fi
[[ -r "${ZDOTDIR:-$HOME}/.zshrc" ]] && . "${ZDOTDIR:-$HOME}/.zshrc"
if [[ -o interactive && -z "${__HARBOR_SHELL_INTEGRATION_LOADED:-}" && "${HARBOR_SHELL_INTEGRATION:-}" != "1" ]]; then
    __HARBOR_SHELL_INTEGRATION_LOADED=1
    export HARBOR_SHELL_INTEGRATION=1
    autoload -Uz add-zsh-hook 2>/dev/null || true

    __harbor_osc7() {
        local LC_ALL=C str="$PWD" len=${#PWD} i ch out=""
        for ((i = 1; i <= len; i++)); do
            ch="${str[i]}"
            case "$ch" in
                [a-zA-Z0-9.~_/-]) out+="$ch" ;;
                *) printf -v ch '%%%02X' "'$ch"; out+="$ch" ;;
            esac
        done
        printf '\033]7;file://%s%s\033\\' "${HOST:-localhost}" "$out"
    }

    __harbor_precmd() {
        local st=$?
        if [[ -n "${__harbor_in_command:-}" ]]; then
            printf '\033]133;D;%d\033\\' "$st"
            unset __harbor_in_command
        fi
        __harbor_osc7
        printf '\033]133;A\033\\'
        local mark=$'%{\033]133;B\033\\%}'
        if [[ "${PROMPT:-}" != *"$mark" ]]; then
            PROMPT="${PROMPT:-}${mark}"
        fi
    }

    __harbor_preexec() {
        __harbor_in_command=1
        printf '\033]133;C\033\\'
    }

    if (( $+functions[add-zsh-hook] )); then
        add-zsh-hook precmd __harbor_precmd
        add-zsh-hook preexec __harbor_preexec
    fi
fi
if [[ -o login && -n "${_HARBOR_ZDOTDIR:-}" ]]; then
    export ZDOTDIR="$_HARBOR_ZDOTDIR"
else
    unset _HARBOR_ZDOTDIR _HARBOR_ORIG_ZDOTDIR
fi
"#;

/// Zsh ZDOTDIR shim `.zlogin`.
pub(super) const ZSH_LOGIN: &str = r#"# Harbor automatic shell integration ZDOTDIR shim (.zlogin).
if [[ -n "${_HARBOR_ORIG_ZDOTDIR:-}" ]]; then
    export ZDOTDIR="$_HARBOR_ORIG_ZDOTDIR"
else
    unset ZDOTDIR
fi
unset _HARBOR_ZDOTDIR _HARBOR_ORIG_ZDOTDIR
[[ -r "${ZDOTDIR:-$HOME}/.zlogin" ]] && . "${ZDOTDIR:-$HOME}/.zlogin"
"#;

/// Fish vendor configuration script loaded via `XDG_DATA_DIRS`.
pub(super) const FISH_CONF: &str = r#"# Harbor automatic shell integration for Fish.
if set -q XDG_DATA_DIRS
    set -l __harbor_cleaned
    for __d in $XDG_DATA_DIRS
        if not string match -q '*/fish_xdg' -- "$__d"
            set -a __harbor_cleaned "$__d"
        end
    end
    if test (count $__harbor_cleaned) -eq 0
        set -gx XDG_DATA_DIRS /usr/local/share /usr/share
    else
        set -gx XDG_DATA_DIRS $__harbor_cleaned
    end
end

if status is-interactive; and not set -q __harbor_shell_integration_loaded; and test "$HARBOR_SHELL_INTEGRATION" != "1"
    set -g __harbor_shell_integration_loaded 1
    set -gx HARBOR_SHELL_INTEGRATION 1

    function __harbor_osc7
        set -l encoded (string escape --style=url -- "$PWD" 2>/dev/null | string replace -a '%2F' '/'; or echo "$PWD")
        set -l host (hostname 2>/dev/null; or echo localhost)
        printf '\033]7;file://%s%s\033\\' "$host" "$encoded"
    end

    function __harbor_postexec --on-event fish_postexec
        set -l st $status
        printf '\033]133;D;%d\033\\' "$st"
    end

    function __harbor_preexec --on-event fish_preexec
        printf '\033]133;C\033\\'
    end

    function __harbor_prompt_mark --on-event fish_prompt
        __harbor_osc7
        printf '\033]133;A\033\\'
    end
end
"#;

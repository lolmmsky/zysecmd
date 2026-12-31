if ($global:__ZyseCmdIntegrated) { return }
$global:__ZyseCmdIntegrated = $true

$global:__ZyseCmdOrigPrompt = $function:prompt
$global:__ZyseCmdHasRun = $false
$global:__ZyseCmdLastError = if ($global:Error.Count -gt 0) { $global:Error[0] } else { $null }
$global:__ZyseCmdEsc = [char]0x1b
$global:__ZyseCmdBel = [char]0x07

function global:prompt {
    $__ok = $?
    $__lastExit = $global:LASTEXITCODE
    $__curErr = if ($global:Error.Count -gt 0) { $global:Error[0] } else { $null }
    $__esc = $global:__ZyseCmdEsc
    $__bel = $global:__ZyseCmdBel
    $__prefix = ''

    if ($global:__ZyseCmdHasRun) {
        $__isNewPsError = ($null -ne $__curErr) -and (-not [Object]::ReferenceEquals($__curErr, $global:__ZyseCmdLastError))
        $__exitCode = if ($__ok) {
            0
        } elseif ($__isNewPsError) {
            1
        } elseif ($null -ne $__lastExit -and $__lastExit -ne 0) {
            $__lastExit
        } else {
            1
        }
        $__prefix += "${__esc}]133;D;${__exitCode}${__bel}"
        $global:__ZyseCmdHasRun = $false
    }
    $global:__ZyseCmdLastError = $__curErr

    if ($PWD.Provider.Name -eq 'FileSystem') {
        $__cwd = $PWD.ProviderPath -replace '\\', '/'
        $__enc = [Uri]::EscapeDataString($__cwd) -replace '%2F', '/' -replace '%3A', ':'
        $__prefix += "${__esc}]7;file:///${__enc}${__bel}"
    }
    $__prefix += "${__esc}]133;A${__bel}"

    $__promptText = if ($global:__ZyseCmdOrigPrompt) {
        $global:LASTEXITCODE = $__lastExit
        & $global:__ZyseCmdOrigPrompt
    } else {
        "PS $($executionContext.SessionState.Path.CurrentLocation)> "
    }

    $global:LASTEXITCODE = $__lastExit
    return "${__prefix}${__promptText}${__esc}]133;B${__bel}"
}

if (Get-Module -Name PSReadLine) {
    try {
        $__zyseOrigHandler = (Get-PSReadLineOption).AddToHistoryHandler
        Set-PSReadLineOption -AddToHistoryHandler ({
            param([string]$line)
            try {
                $__esc = $global:__ZyseCmdEsc
                $__bel = $global:__ZyseCmdBel
                if (-not [string]::IsNullOrEmpty($line)) {
                    $__b64 = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($line))
                    [Console]::Write("${__esc}]6973;cmd;${__b64}${__bel}${__esc}]133;C${__bel}")
                } else {
                    [Console]::Write("${__esc}]133;C${__bel}")
                }
                $global:__ZyseCmdHasRun = $true
            } catch {}
            if ($__zyseOrigHandler -is [scriptblock]) {
                return (& $__zyseOrigHandler $line)
            } elseif ($null -ne $__zyseOrigHandler) {
                return $__zyseOrigHandler.Invoke($line)
            } else {
                return $true
            }
        }.GetNewClosure())
    } catch {}
}

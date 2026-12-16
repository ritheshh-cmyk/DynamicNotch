param(
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$RunnerArgs
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$Runner = Join-Path $PSScriptRoot "runner.py"

$PreferredPy = "C:\Users\rithesh\AppData\Local\Programs\Python\Python314\python.exe"
if (Test-Path $PreferredPy) {
    $Python = $PreferredPy
} else {
    $Cmd = Get-Command python -ErrorAction SilentlyContinue
    if (-not $Cmd) {
        Write-Error "Python 3.14 not found at $PreferredPy and 'python' is not on PATH."
        exit 2
    }
    $Python = $Cmd.Source
}

Push-Location $RepoRoot
try {
    & $Python $Runner @RunnerArgs
    exit $LASTEXITCODE
} finally {
    Pop-Location
}

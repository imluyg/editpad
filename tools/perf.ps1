# B1: run the in-crate headless perf probe in RELEASE and capture one PERF_JSON line.
#
# Why a script instead of a test: the probe must run in release (debug numbers are
# meaningless), and the JSON has to land in the working tree so the ledger can
# compare two runs. R-1: ms are only ever compared relatively (run A vs run B),
# never against an absolute budget.
#
# Usage (repo root):
#   powershell -ExecutionPolicy Bypass -File .\tools\perf.ps1
#   powershell -ExecutionPolicy Bypass -File .\tools\perf.ps1 -Out tmp\perf-a.json
#
# NOTE: keep this file ASCII-only (a BOM-less .ps1 is decoded as ANSI by the
# harness shell, so non-ASCII literals would arrive mangled -- same rule as
# ledger-check.ps1 and gen-bench-log.ps1).

[CmdletBinding()]
param(
    # Where the JSON line is written (relative to the repo root).
    [string] $Out = 'tmp\perf-latest.json',
    # Test-name filter; the probe test is ignored by default and runs with --ignored.
    [string] $Filter = 'perf_probe'
)

# Native commands (cargo) write progress to stderr; 'Stop' would turn that into a
# terminating NativeCommandError on Windows PowerShell 5.1. Check $LASTEXITCODE instead.
$ErrorActionPreference = 'Continue'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    Write-Host '--- perf.ps1: cargo test --release (probe) ---'
    $log = (& cargo test --release -p editpad --bin editpad $Filter -- --ignored --nocapture 2>&1 | Out-String)
    $code = $LASTEXITCODE
    if ($code -ne 0) {
        Write-Host ('FAIL  cargo test exited ' + $code)
        Write-Host $log
        exit 1
    }
    $line = ($log -split "`r?`n" | Where-Object { $_ -match '^PERF_JSON ' } | Select-Object -Last 1)
    if (-not $line) {
        Write-Host 'FAIL  no PERF_JSON line; did the probe skip (debug profile)?'
        Write-Host $log
        exit 1
    }
    $json = $line.Substring('PERF_JSON '.Length)
    # Parse once here: malformed JSON fails now, not when the ledger tries to read it.
    $null = $json | ConvertFrom-Json
    $dir = Split-Path -Parent $Out
    if ($dir -and -not (Test-Path -LiteralPath $dir)) {
        New-Item -ItemType Directory -Path $dir | Out-Null
    }
    [System.IO.File]::WriteAllText(
        (Join-Path $root $Out),
        $json + "`n",
        (New-Object System.Text.UTF8Encoding($false))
    )
    Write-Host ('ok    probe exit=' + $code + ' -> ' + $Out)
    Write-Host $json
    exit 0
}
finally {
    Pop-Location
}

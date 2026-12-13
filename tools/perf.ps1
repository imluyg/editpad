# B1: run the in-crate headless perf probe in RELEASE, sample its peak working set,
# and write one JSON object (probe metrics + rss_peak_kb).
#
# Why a script instead of a test: the probe must run in release (debug numbers are
# meaningless) and RSS cannot be read from inside without a system dependency, so
# the parent process samples `WorkingSet64` while the probe runs.
# R-1: ms are only ever compared relatively (run A vs run B), never against an
# absolute budget; `rss_peak_kb` is a peak over the whole probe run.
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
    # Where the JSON object is written (relative to the repo root).
    [string] $Out = 'tmp\perf-latest.json',
    # Test-name filter; the probe is ignored by default and runs with --ignored.
    [string] $Filter = 'perf_probe',
    # Sanity floor for the sampled peak RSS: below this the sampling is broken,
    # not the editor getting smaller (an iced window alone is tens of MB).
    [int] $RssFloorKb = 10240
)

# Native commands (cargo) write progress to stderr; 'Stop' would turn that into a
# terminating NativeCommandError on Windows PowerShell 5.1. Check $LASTEXITCODE instead.
$ErrorActionPreference = 'Continue'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    Write-Host '--- perf.ps1: build test exe (release, --no-run) ---'
    $meta = (& cargo test --release -p editpad --bin editpad --no-run --message-format=json 2>&1 | Out-String)
    $code = $LASTEXITCODE
    if ($code -ne 0) {
        Write-Host ('FAIL  cargo --no-run exited ' + $code)
        Write-Host $meta
        exit 1
    }
    $exe = $null
    foreach ($raw in ($meta -split "`r?`n")) {
        $t = $raw.Trim()
        if (-not $t.StartsWith('{')) { continue }
        try { $o = $t | ConvertFrom-Json } catch { continue }
        if ($o.reason -eq 'compiler-artifact' -and $o.executable) { $exe = $o.executable }
    }
    if (-not $exe) {
        Write-Host 'FAIL  no test executable in cargo metadata output'
        exit 1
    }
    Write-Host ('     exe = ' + $exe)

    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $exe
    $psi.Arguments = ($Filter + ' --ignored --nocapture')
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $p = [System.Diagnostics.Process]::Start($psi)
    $peak = 0L
    while (-not $p.HasExited) {
        try {
            # Process caches property values; Refresh() is what makes the sample live.
            $p.Refresh()
            if ($p.WorkingSet64 -gt $peak) { $peak = $p.WorkingSet64 }
        } catch { }
        Start-Sleep -Milliseconds 15
    }
    $stdout = $p.StandardOutput.ReadToEnd()
    $stderr = $p.StandardError.ReadToEnd()
    if ($p.ExitCode -ne 0) {
        Write-Host ('FAIL  probe exited ' + $p.ExitCode)
        Write-Host $stdout
        Write-Host $stderr
        exit 1
    }
    $line = (($stdout -split "`r?`n") | Where-Object { $_ -match '^PERF_JSON ' } | Select-Object -Last 1)
    if (-not $line) {
        Write-Host 'FAIL  no PERF_JSON line; did the probe skip (debug profile)?'
        Write-Host $stdout
        exit 1
    }
    $obj = $line.Substring('PERF_JSON '.Length) | ConvertFrom-Json
    $rssKb = [int]($peak / 1024)
    $obj | Add-Member -NotePropertyName 'rss_peak_kb' -NotePropertyValue $rssKb -Force
    $obj | Add-Member -NotePropertyName 'rss_floor_kb' -NotePropertyValue $RssFloorKb -Force
    if ($rssKb -lt $RssFloorKb) {
        Write-Host ('FAIL  rss_peak_kb=' + $rssKb + ' < floor ' + $RssFloorKb + ' (sampling broken?)')
        exit 1
    }
    $json = ($obj | ConvertTo-Json -Compress -Depth 6)
    $dir = Split-Path -Parent $Out
    if ($dir -and -not (Test-Path -LiteralPath $dir)) {
        New-Item -ItemType Directory -Path $dir | Out-Null
    }
    [System.IO.File]::WriteAllText(
        (Join-Path $root $Out),
        $json + "`n",
        (New-Object System.Text.UTF8Encoding($false))
    )
    Write-Host ('ok    probe exit=' + $p.ExitCode + ' -> ' + $Out)
    Write-Host $json
    exit 0
}
finally {
    Pop-Location
}

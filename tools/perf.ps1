# B1/B2: run the in-crate headless perf probe in RELEASE, sample its peak working set,
# write one JSON object, and (optionally) compare it against a saved baseline.
#
# Why a script instead of a test: the probe must run in release (debug numbers are
# meaningless) and RSS cannot be read from inside without a system dependency, so
# the parent process samples `WorkingSet64` while the probe runs.
# R-1: ms are only ever compared relatively (run A vs run B), never against an
# absolute budget; a regression is `current > baseline * (1 + MaxRegressPct/100)`.
#
# Usage (repo root):
#   powershell -ExecutionPolicy Bypass -File .\tools\perf.ps1 -Out docs\perf-baseline.json
#   powershell -ExecutionPolicy Bypass -File .\tools\perf.ps1 -Baseline docs\perf-baseline.json
#   powershell -ExecutionPolicy Bypass -File .\tools\perf.ps1 -SelfTest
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
    [int] $RssFloorKb = 10240,
    # Saved baseline to compare against (empty = no comparison).
    [string] $Baseline = '',
    # Any metric that grew more than this many percent vs the baseline fails.
    [int] $MaxRegressPct = 20,
    # Compare two synthetic objects instead of running the probe.
    [switch] $SelfTest
)

# Metadata keys are not metrics: they are reported but never compared.
$script:MetaKeys = @('profile', 'version', 'samples', 'fixture', 'viewport', 'theme', 'rss_floor_kb')

function Get-PerfMetricLeaves {
    param([object] $Obj)
    $acc = [ordered]@{}
    $walk = $null
    $walk = {
        param($node, $prefix)
        if ($null -eq $node) { return }
        if ($node -is [System.Management.Automation.PSCustomObject]) {
            foreach ($p in $node.PSObject.Properties) {
                $name = $p.Name
                if ($prefix) { $name = $prefix + '.' + $p.Name }
                & $walk $p.Value $name
            }
            return
        }
        if (-not $prefix) { return }
        if ($script:MetaKeys -contains $prefix) { return }
        if ($node -is [int] -or $node -is [long] -or $node -is [double] -or $node -is [decimal]) {
            $acc[$prefix] = [double] $node
        }
    }
    & $walk $Obj ''
    return $acc
}

function Invoke-PerfCompare {
    param([object] $BaselineObj, [object] $CurrentObj, [int] $MaxPct)
    $b = Get-PerfMetricLeaves $BaselineObj
    $c = Get-PerfMetricLeaves $CurrentObj
    $fails = New-Object System.Collections.Generic.List[string]
    $notes = New-Object System.Collections.Generic.List[string]
    foreach ($k in $b.Keys) {
        if (-not $c.Contains($k)) {
            $fails.Add('missing metric (contract drift): ' + $k)
            continue
        }
        $bv = $b[$k]
        $cv = $c[$k]
        if ($bv -le 0) { continue }
        $pct = ($cv - $bv) / $bv * 100.0
        $line = ('{0}: {1:N3} -> {2:N3} ({3:+0.0;-0.0}%)' -f $k, $bv, $cv, $pct)
        if ($pct -gt $MaxPct) { $fails.Add('regressed ' + $line) } else { $notes.Add($line) }
    }
    foreach ($k in $c.Keys) {
        if (-not $b.Contains($k)) { $notes.Add('new metric (not in baseline): ' + $k) }
    }
    [pscustomobject]@{ Failures = $fails; Notes = $notes }
}

if ($SelfTest) {
    # Three cases, one per behaviour the ledger relies on: noise passes,
    # a >threshold regression fails, and a vanished key fails (contract drift).
    $json = '{"open_ms":{"20k":10.0,"100k":20.0},"scroll_ms":{"20k":5.0},"samples":12,"version":"x","rss_floor_kb":1024}'
    $base = $json | ConvertFrom-Json
    $noise = '{"open_ms":{"20k":11.0,"100k":20.0},"scroll_ms":{"20k":5.0},"samples":12,"version":"x","rss_floor_kb":1024}' | ConvertFrom-Json
    $regress = '{"open_ms":{"20k":13.0,"100k":20.0},"scroll_ms":{"20k":5.0},"samples":12,"version":"x","rss_floor_kb":1024}' | ConvertFrom-Json
    $drift = '{"open_ms":{"20k":11.0},"scroll_ms":{"20k":5.0},"samples":12,"version":"x","rss_floor_kb":1024}' | ConvertFrom-Json
    $r1 = Invoke-PerfCompare -BaselineObj $base -CurrentObj $noise -MaxPct 20
    $r2 = Invoke-PerfCompare -BaselineObj $base -CurrentObj $regress -MaxPct 20
    $r3 = Invoke-PerfCompare -BaselineObj $base -CurrentObj $drift -MaxPct 20
    $okAll = ($r1.Failures.Count -eq 0) -and ($r2.Failures.Count -eq 1) -and ($r3.Failures.Count -eq 1)
    $okAll = $okAll -and ($r2.Failures[0] -like 'regressed open_ms.20k*') -and ($r3.Failures[0] -like '*missing metric*100k*')
    if (-not $okAll) {
        Write-Host ('FAIL  selftest: noise=' + $r1.Failures.Count + ' regress=' + $r2.Failures.Count + ' drift=' + $r3.Failures.Count)
        foreach ($r in @($r1, $r2, $r3)) { foreach ($f in $r.Failures) { Write-Host ('      ' + $f) } }
        exit 1
    }
    Write-Host 'ok    selftest: +10% noise passes, +30% regression fails, missing key fails'
    exit 0
}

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
    if ($Baseline) {
        if (-not (Test-Path -LiteralPath $Baseline)) {
            Write-Host ('FAIL  baseline not found: ' + $Baseline)
            exit 1
        }
        $bp = (Resolve-Path -LiteralPath $Baseline).Path
        $bobj = [System.IO.File]::ReadAllText($bp) | ConvertFrom-Json
        $cmp = Invoke-PerfCompare -BaselineObj $bobj -CurrentObj $obj -MaxPct $MaxRegressPct
        foreach ($n in $cmp.Notes) { Write-Host ('     ' + $n) }
        foreach ($f in $cmp.Failures) { Write-Host ('FAIL  ' + $f) }
        if ($cmp.Failures.Count -gt 0) {
            Write-Host ('--- perf.ps1: FAIL (' + $cmp.Failures.Count + ' metric(s) failed vs ' + $Baseline + ', threshold +' + $MaxRegressPct + '%) ---')
            exit 1
        }
        Write-Host ('ok    compare vs ' + $Baseline + ' (max regress ' + $MaxRegressPct + '%)')
    }
    exit 0
}
finally {
    Pop-Location
}

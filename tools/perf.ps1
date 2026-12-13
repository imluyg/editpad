# B1/B2/C1: run the in-crate headless perf probes in RELEASE, sample peak working set,
# write one JSON object, compare against a saved baseline, or build the undo-stack table.
#
# Why a script instead of a test: the probes must run in release (debug numbers are
# meaningless) and RSS cannot be read from inside without a system dependency, so the
# parent process samples `WorkingSet64` while the probe runs.
# R-1: ms are only ever compared relatively (run A vs run B); a regression is
# `current > baseline * (1 + MaxRegressPct/100)`.
#
# Usage (repo root):
#   powershell -ExecutionPolicy Bypass -File .\tools\perf.ps1 -Out docs\perf-baseline.json
#   powershell -ExecutionPolicy Bypass -File .\tools\perf.ps1 -Baseline docs\perf-baseline.json
#   powershell -ExecutionPolicy Bypass -File .\tools\perf.ps1 -UndoTable -Out docs\perf-undo-baseline.json
#   powershell -ExecutionPolicy Bypass -File .\tools\perf.ps1 -SelfTest
#
# NOTE: keep this file ASCII-only (a BOM-less .ps1 is decoded as ANSI by the
# harness shell, so non-ASCII literals would arrive mangled -- same rule as
# ledger-check.ps1 and gen-bench-log.ps1).

[CmdletBinding()]
param(
    # Where the JSON is written (relative to the repo root).
    [string] $Out = 'tmp\perf-latest.json',
    # Saved baseline to compare against (empty = no comparison).
    [string] $Baseline = '',
    # Any metric that grew more than this many percent vs the baseline fails.
    [int] $MaxRegressPct = 20,
    # Sanity floor for the sampled peak RSS: below this the sampling is broken,
    # not the editor getting smaller (an iced window alone is tens of MB).
    [int] $RssFloorKb = 10240,
    # C1: run the undo-stack table (0/1k/10k/100k edits) instead of the main probe.
    [switch] $UndoTable,
    # C1: allowed RSS growth between 1k and 100k undo steps (the stack is capped at
    # MAX_UNDO = 512 snapshots, so this must stay near zero).
    [int] $UndoRssBudgetKb = 8192,
    # C2: run the 100 MB big-file open breakdown instead of the main probe.
    [switch] $BigFile,
    # C2: fixture path (generated on demand; keep it under tmp/, never in the repo).
    [string] $BigFilePath = 'tmp\perf-big-100mb.txt',
    # C2: peak RSS floor for the big-file run (100 MB of text must show up somewhere).
    [int] $BigFileRssFloorKb = 153600,
    # Compare two synthetic objects instead of running any probe.
    [switch] $SelfTest
)

# Metadata keys are not metrics: they are reported but never compared.
$script:MetaKeys = @('profile', 'version', 'samples', 'fixture', 'viewport', 'theme', 'rss_floor_kb', 'scenario', 'undo_cap', 'doc_lines')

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

function Get-ProbeExe {
    Write-Host '--- perf.ps1: build test exe (release, --no-run) ---'
    $meta = (& cargo test --release -p editpad --bin editpad --no-run --message-format=json 2>&1 | Out-String)
    if ($LASTEXITCODE -ne 0) {
        Write-Host ('FAIL  cargo --no-run exited ' + $LASTEXITCODE)
        Write-Host $meta
        return $null
    }
    $exe = $null
    foreach ($raw in ($meta -split "`r?`n")) {
        $t = $raw.Trim()
        if (-not $t.StartsWith('{')) { continue }
        try { $o = $t | ConvertFrom-Json } catch { continue }
        if ($o.reason -eq 'compiler-artifact' -and $o.executable) { $exe = $o.executable }
    }
    if (-not $exe) { Write-Host 'FAIL  no test executable in cargo metadata output'; return $null }
    Write-Host ('     exe = ' + $exe)
    return $exe
}

function Invoke-ProbeRun {
    param([string] $Exe, [string] $NameFilter, [hashtable] $EnvVars = @{})
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $Exe
    $psi.Arguments = ($NameFilter + ' --ignored --nocapture')
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    foreach ($k in $EnvVars.Keys) {
        try { $psi.EnvironmentVariables[[string]$k] = [string]$EnvVars[$k] }
        catch { $psi.Environment[[string]$k] = [string]$EnvVars[$k] }
    }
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
    $line = (($stdout -split "`r?`n") | Where-Object { $_ -match '^PERF_JSON ' } | Select-Object -Last 1)
    [pscustomobject]@{
        ExitCode = $p.ExitCode
        Json = $(if ($line) { $line.Substring('PERF_JSON '.Length) | ConvertFrom-Json } else { $null })
        Stdout = $stdout
        Stderr = $stderr
        RssKb = [int]($peak / 1024)
    }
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

$ErrorActionPreference = 'Continue'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $exe = Get-ProbeExe
    if (-not $exe) { exit 1 }

    if ($UndoTable) {
        # C1: the undo stack is capped at MAX_UNDO snapshots, so RSS must saturate;
        # `undo_kept == min(steps, cap)` is the count-based self-check.
        $rows = @()
        foreach ($n in @(0, 1000, 10000, 100000)) {
            Write-Host ('--- undo table: steps=' + $n + ' ---')
            $r = Invoke-ProbeRun -Exe $exe -NameFilter 'perf_undo_stack' -EnvVars @{ PERF_UNDO_STEPS = [string]$n }
            if ($r.ExitCode -ne 0 -or -not $r.Json) {
                Write-Host ('FAIL  probe exit=' + $r.ExitCode)
                Write-Host $r.Stdout
                Write-Host $r.Stderr
                exit 1
            }
            if ($r.RssKb -lt $RssFloorKb) {
                Write-Host ('FAIL  rss_peak_kb=' + $r.RssKb + ' < floor ' + $RssFloorKb + ' (sampling broken?)')
                exit 1
            }
            $rows += [pscustomobject]@{
                steps = [int]$n
                kept = [int]$r.Json.undo_kept
                cap = [int]$r.Json.undo_cap
                rss_kb = $r.RssKb
            }
        }
        $baseKb = ($rows | Where-Object { $_.steps -eq 0 }).rss_kb
        foreach ($row in $rows) {
            $row | Add-Member -NotePropertyName rss_delta_kb -NotePropertyValue ([int]($row.rss_kb - $baseKb))
            Write-Host ('     steps=' + $row.steps + ' kept=' + $row.kept + '/' + $row.cap + ' rss=' + $row.rss_kb + ' KB (+' + $row.rss_delta_kb + ')')
        }
        $bad = New-Object System.Collections.Generic.List[string]
        foreach ($row in $rows) {
            $want = [Math]::Min($row.steps, $row.cap)
            if ($row.kept -ne $want) { $bad.Add('kept mismatch at steps=' + $row.steps + ': ' + $row.kept + ' != ' + $want) }
        }
        $grow = ($rows | Where-Object { $_.steps -eq 100000 }).rss_kb - ($rows | Where-Object { $_.steps -eq 1000 }).rss_kb
        if ($grow -gt $UndoRssBudgetKb) {
            $bad.Add('100k vs 1k grew ' + $grow + ' KB > budget ' + $UndoRssBudgetKb)
        }
        $obj = [pscustomobject]@{
            scenario = 'undo'
            profile = 'release'
            version = (($rows | Select-Object -First 1) | ForEach-Object { '0.1.5' })
            fixture = 'row-%05d + 26 letters + 10 digits, 50000 lines, insert_str("x\n") per step'
            undo_cap = ($rows | Select-Object -First 1).cap
            rss_floor_kb = $RssFloorKb
            rows = @($rows | ForEach-Object { [pscustomobject]@{ steps = $_.steps; kept = $_.kept; rss_kb = $_.rss_kb; rss_delta_kb = $_.rss_delta_kb } })
        }
        $dir = Split-Path -Parent $Out
        if ($dir -and -not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Path $dir | Out-Null }
        [System.IO.File]::WriteAllText(
            (Join-Path $root $Out),
            (($obj | ConvertTo-Json -Compress -Depth 6) + "`n"),
            (New-Object System.Text.UTF8Encoding($false))
        )
        Write-Host ('ok    undo table -> ' + $Out)
        if ($bad.Count -gt 0) {
            foreach ($m in $bad) { Write-Host ('FAIL  ' + $m) }
            exit 1
        }
        Write-Host 'ok    undo table: stack saturates at the cap, RSS growth within budget'
        exit 0
    }

    if ($BigFile) {
        $path = $BigFilePath
        if (-not [System.IO.Path]::IsPathRooted($path)) { $path = Join-Path $root $path }
        if (-not (Test-Path -LiteralPath $path)) {
            Write-Host ('--- generating 100 MB fixture: ' + $path + ' ---')
            $line = '0123456789' * 8
            $chunk = (($line + "`n") * 13000)
            $sw = New-Object System.IO.StreamWriter($path, $false, (New-Object System.Text.UTF8Encoding($false)))
            for ($i = 0; $i -lt 100; $i++) { $sw.Write($chunk) }
            $sw.Dispose()
        }
        $info = Get-Item -LiteralPath $path
        $sizeMb = [Math]::Round($info.Length / 1MB, 1)
        Write-Host ('     fixture = ' + $path + ' (' + $sizeMb + ' MB)')
        $r = Invoke-ProbeRun -Exe $exe -NameFilter 'perf_bigfile' -EnvVars @{ PERF_BIGFILE = $path }
        if ($r.ExitCode -ne 0 -or -not $r.Json) {
            Write-Host ('FAIL  probe exit=' + $r.ExitCode)
            Write-Host $r.Stdout
            Write-Host $r.Stderr
            exit 1
        }
        $obj = $r.Json
        $obj | Add-Member -NotePropertyName 'rss_peak_kb' -NotePropertyValue $r.RssKb -Force
        $obj | Add-Member -NotePropertyName 'rss_floor_kb' -NotePropertyValue $BigFileRssFloorKb -Force
        $obj | Add-Member -NotePropertyName 'fixture_mb' -NotePropertyValue $sizeMb -Force
        $bad = New-Object System.Collections.Generic.List[string]
        if ($r.RssKb -lt $BigFileRssFloorKb) { $bad.Add('rss_peak_kb=' + $r.RssKb + ' < floor ' + $BigFileRssFloorKb) }
        if ($obj.bytes -lt 90MB -or $obj.bytes -gt 110MB) { $bad.Add('fixture bytes out of range: ' + $obj.bytes) }
        if ([double]$obj.open_ms.total -le 0) { $bad.Add('open_ms.total must be > 0') }
        if ([double]$obj.warm_frame_ms -ge [double]$obj.open_ms.total) {
            $bad.Add('warm frame slower than the whole open: ' + $obj.warm_frame_ms + ' vs ' + $obj.open_ms.total)
        }
        $json = ($obj | ConvertTo-Json -Compress -Depth 6)
        $dir = Split-Path -Parent $Out
        if ($dir -and -not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Path $dir | Out-Null }
        [System.IO.File]::WriteAllText(
            (Join-Path $root $Out),
            $json + "`n",
            (New-Object System.Text.UTF8Encoding($false))
        )
        Write-Host ('ok    bigfile -> ' + $Out)
        Write-Host $json
        if ($bad.Count -gt 0) {
            foreach ($m in $bad) { Write-Host ('FAIL  ' + $m) }
            exit 1
        }
        Write-Host 'ok    bigfile: fixture, RSS floor and warm-frame sanity all pass'
        exit 0
    }

    $r = Invoke-ProbeRun -Exe $exe -NameFilter 'perf_probe'
    if ($r.ExitCode -ne 0 -or -not $r.Json) {
        Write-Host ('FAIL  probe exited ' + $r.ExitCode)
        Write-Host $r.Stdout
        Write-Host $r.Stderr
        exit 1
    }
    $obj = $r.Json
    $rssKb = $r.RssKb
    $obj | Add-Member -NotePropertyName 'rss_peak_kb' -NotePropertyValue $rssKb -Force
    $obj | Add-Member -NotePropertyName 'rss_floor_kb' -NotePropertyValue $RssFloorKb -Force
    if ($rssKb -lt $RssFloorKb) {
        Write-Host ('FAIL  rss_peak_kb=' + $rssKb + ' < floor ' + $RssFloorKb + ' (sampling broken?)')
        exit 1
    }
    $json = ($obj | ConvertTo-Json -Compress -Depth 6)
    $dir = Split-Path -Parent $Out
    if ($dir -and -not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Path $dir | Out-Null }
    [System.IO.File]::WriteAllText(
        (Join-Path $root $Out),
        $json + "`n",
        (New-Object System.Text.UTF8Encoding($false))
    )
    Write-Host ('ok    probe exit=' + $r.ExitCode + ' -> ' + $Out)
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

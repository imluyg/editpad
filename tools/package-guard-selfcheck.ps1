# Self-check for package.ps1 release guards. Uses throwaway git repos under
# the OS temp directory; never tags or packages the real workspace.
# Keep this file ASCII-only so Windows PowerShell 5.1 can read it without a BOM.

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
$packageScript = Join-Path $repoRoot 'package.ps1'
if (-not (Test-Path -LiteralPath $packageScript)) { throw "missing $packageScript" }
$git = (Get-Command git -ErrorAction Stop).Source
$hostExe = (Get-Process -Id $PID).Path
$base = Join-Path $env:TEMP ("editpad-package-guard-" + [guid]::NewGuid().ToString('N'))
$tempRoot = [IO.Path]::GetFullPath($env:TEMP).TrimEnd('\', '/')
$resolvedBase = [IO.Path]::GetFullPath($base)
if (-not $resolvedBase.StartsWith($tempRoot + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
    throw "refusing to use a temp path outside TEMP: $resolvedBase"
}
New-Item -ItemType Directory -Force -Path $base | Out-Null
$caseNo = 0

function Assert-True {
    param([bool] $Condition, [string] $Message)
    if (-not $Condition) { throw "ASSERT FAILED: $Message" }
}

function New-TestRepo {
    $script:caseNo++
    $repo = Join-Path $base ("case{0}" -f $script:caseNo)
    New-Item -ItemType Directory -Force -Path $repo | Out-Null
    Copy-Item -LiteralPath $packageScript -Destination $repo
    $cargo = @(
        '[workspace]',
        'members = []',
        '',
        '[workspace.package]',
        'version = "0.2.0"',
        ''
    ) -join "`n"
    Set-Content -LiteralPath (Join-Path $repo 'Cargo.toml') -Value $cargo -Encoding ASCII
    & $git -C $repo init -q
    if ($LASTEXITCODE -ne 0) { throw 'git init failed' }
    & $git -C $repo config user.email 'package-guard@example.invalid'
    & $git -C $repo config user.name 'Editpad Guard Test'
    & $git -C $repo config core.autocrlf false
    & $git -C $repo add -- package.ps1 Cargo.toml
    & $git -C $repo -c commit.gpgsign=false commit -q -m 'guard fixture'
    if ($LASTEXITCODE -ne 0) { throw 'git commit failed' }
    & $git -C $repo tag v0.2.0
    if ($LASTEXITCODE -ne 0) { throw 'git tag failed' }
    return $repo
}

function Invoke-PackageGuard {
    param([string] $Repo, [string[]] $Arguments)
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $output = (& $hostExe -NoProfile -File (Join-Path $Repo 'package.ps1') @Arguments 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $ErrorActionPreference = $prev
    return [pscustomobject]@{ ExitCode = $code; Output = $output }
}

try {
    # 1. Matching tag + clean tracked tree + untracked scratch: pass.
    $repo = New-TestRepo
    New-Item -ItemType Directory -Force -Path (Join-Path $repo 'tmp') | Out-Null
    Set-Content -LiteralPath (Join-Path $repo 'tmp\scratch.txt') -Value 'scratch' -Encoding ASCII
    $r = Invoke-PackageGuard -Repo $repo -Arguments @('-CheckOnly')
    Assert-True ($r.ExitCode -eq 0) ("matching tag should pass, got exit {0}: {1}" -f $r.ExitCode, $r.Output)
    Assert-True ($r.Output -match 'release checks passed') 'success output should identify the release checks'

    # 2. Tag exists but names a different version: fail.
    $repo = New-TestRepo
    & $git -C $repo tag -d v0.2.0 | Out-Null
    & $git -C $repo tag v0.1.9
    $r = Invoke-PackageGuard -Repo $repo -Arguments @('-CheckOnly')
    Assert-True ($r.ExitCode -ne 0) 'mismatched tag should fail'
    Assert-True ($r.Output -match 'does not match workspace version') ("mismatch message missing: {0}" -f $r.Output)

    # 3. No tag at all: fail with the tag instruction.
    $repo = New-TestRepo
    & $git -C $repo tag -d v0.2.0 | Out-Null
    $r = Invoke-PackageGuard -Repo $repo -Arguments @('-CheckOnly')
    Assert-True ($r.ExitCode -ne 0) 'untagged HEAD should fail'
    Assert-True ($r.Output -match 'HEAD is not tagged') ("untagged message missing: {0}" -f $r.Output)

    # 4. Tracked file modified: fail.
    $repo = New-TestRepo
    Add-Content -LiteralPath (Join-Path $repo 'Cargo.toml') -Value '# local edit' -Encoding ASCII
    $r = Invoke-PackageGuard -Repo $repo -Arguments @('-CheckOnly')
    Assert-True ($r.ExitCode -ne 0) 'modified tracked file should fail'
    Assert-True ($r.Output -match 'tracked files have uncommitted changes') ("dirty-tree message missing: {0}" -f $r.Output)

    # 5. Existing artifact: refuse by default, allow with explicit -Overwrite.
    $repo = New-TestRepo
    $dist = Join-Path $repo 'dist'
    New-Item -ItemType Directory -Force -Path $dist | Out-Null
    Set-Content -LiteralPath (Join-Path $dist 'Editpad-0.2.0-win64.zip') -Value 'old' -Encoding ASCII
    $r = Invoke-PackageGuard -Repo $repo -Arguments @('-CheckOnly')
    Assert-True ($r.ExitCode -ne 0) 'existing artifact should fail without -Overwrite'
    Assert-True ($r.Output -match 'release artifact already exists') ("artifact message missing: {0}" -f $r.Output)
    $r = Invoke-PackageGuard -Repo $repo -Arguments @('-CheckOnly', '-Overwrite')
    Assert-True ($r.ExitCode -eq 0) ("-Overwrite should allow the guard to pass: {0}" -f $r.Output)

    Write-Host ("package guard self-check passed: {0} cases" -f $script:caseNo)
}
finally {
    if (Test-Path -LiteralPath $resolvedBase) { Remove-Item -LiteralPath $resolvedBase -Recurse -Force }
}

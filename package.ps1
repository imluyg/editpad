# P72 release packaging: build -> verify -> stage -> zip -> SHA256.
#
# Usage (run from repo root, inside the harness PowerShell session):
#   & .\package.ps1             # full flow (includes release build)
#   & .\package.ps1 -SkipBuild  # repackage existing exe only
#   & .\package.ps1 -SkipCheck  # skip the release-tag check (local trials)
#   & .\package.ps1 -CheckOnly  # run provenance/artifact guards only
#   & .\package.ps1 -Overwrite  # replace an existing same-version artifact
#
# Output: dist/Editpad-<version>-win64.zip (exe + README + license) and
# dist/Editpad-<version>-sha256.txt (full hashes for the release page).
# dist/ is gitignored (artifacts are reproducible).
# NOTE: keep this file ASCII-only. The harness shell reads .ps1 files
# without a BOM using the legacy ANSI codepage, so non-ASCII comments
# would turn into mojibake and can break parsing.

param([switch]$SkipBuild, [switch]$SkipCheck, [switch]$CheckOnly, [switch]$Overwrite)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot

# Cargo location: PATH first (custom toolchains, CI images), then CARGO_HOME,
# then the default per-user install. A single hard-coded path breaks the whole
# script on any machine that puts cargo elsewhere.
function Resolve-Cargo {
    $found = Get-Command cargo -ErrorAction SilentlyContinue
    if ($found) { return $found.Source }
    if ($env:CARGO_HOME) {
        $p = Join-Path $env:CARGO_HOME 'bin\cargo.exe'
        if (Test-Path -LiteralPath $p) { return $p }
    }
    $p = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
    if (Test-Path -LiteralPath $p) { return $p }
    throw 'cargo not found - put it on PATH or set CARGO_HOME'
}
$cargo = Resolve-Cargo

# Git is used for the release check and for the revision line in the checksum
# file. Resolved once; absence is non-fatal because packaging does not need it.
function Resolve-Git {
    $found = Get-Command git -ErrorAction SilentlyContinue
    if ($found) { return $found.Source }
    if ($env:EDITPAD_GIT) {
        if (Test-Path -LiteralPath $env:EDITPAD_GIT) { return $env:EDITPAD_GIT }
    }
    # 注册表按机器实况给出安装目录（与 crates/app/build.rs 读 KitsRoot10 同一
    # 手法）。此前这里写死过一个个人盘符路径，等于把一个人的环境塞进仓库脚本。
    foreach ($hive in 'HKLM:\SOFTWARE\GitForWindows', 'HKCU:\SOFTWARE\GitForWindows') {
        $ip = (Get-ItemProperty -LiteralPath $hive -ErrorAction SilentlyContinue).InstallPath
        if ($ip) {
            $exe = Join-Path $ip 'cmd\git.exe'
            if (Test-Path -LiteralPath $exe) { return $exe }
        }
    }
    foreach ($p in @("$env:ProgramFiles\Git\cmd\git.exe", "${env:ProgramFiles(x86)}\Git\cmd\git.exe")) {
        if (Test-Path -LiteralPath $p) { return $p }
    }
    return $null
}
$git = Resolve-Git
$rev = ''
if ($git) { $rev = (& $git -C $root rev-parse --short HEAD 2>$null) }

# 0. Release traceability: a package must come from a tagged, clean revision so
#    the zip can be traced back to its source. Skipped with -SkipCheck, and also
#    skipped (with a warning) when git is unavailable - packaging itself does
#    not depend on git.
$tag = ''
if (-not $SkipCheck) {
    if ($git) {
        # Only tracked changes affect what a tag can reproduce. Untracked local
        # scratch (tmp/, logs, extracted notes) must not block a release.
        $dirty = & $git -C $root status --porcelain --untracked-files=no
        if ($dirty) { throw 'tracked files have uncommitted changes - commit before packaging (or pass -SkipCheck)' }
        # ⚠️ 本机实测：$ErrorActionPreference='Stop' 下，未打 tag 的 HEAD 上跑
        # `git describe --tags --exact-match` 会抛 RemoteException（原生 stderr 被
        # 转成 ErrorRecord，`2>$null` 也拦不住），把下面那句人话提示顶成难懂报错
        # ——而这恰是最常见的路径。取码期间临时放宽，按 $LASTEXITCODE 判定。
        $prevEAP = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        $tag = & $git -C $root describe --tags --exact-match HEAD 2>$null
        if ($LASTEXITCODE -ne 0) { $tag = $null }
        $ErrorActionPreference = $prevEAP
        if (-not $tag) { throw 'HEAD is not tagged - tag the release commit before packaging (or pass -SkipCheck)' }
        $tag = "$tag".Trim()
        Write-Host ("== release: {0} @ {1} ==" -f $tag, $rev)
    } else {
        Write-Warning 'git not found - skipping release-tag check'
    }
}

# Version comes from [workspace.package]. The match is scoped to that single
# table so a top-level `version = ` line appearing earlier can never win.
$cargoTomlPath = Join-Path $root 'Cargo.toml'
$cargoToml = Get-Content -LiteralPath $cargoTomlPath
$table = $cargoToml | Select-String -Pattern '^\s*\[workspace\.package\]\s*$' | Select-Object -First 1
if (-not $table) { throw "no [workspace.package] table in $cargoTomlPath" }
$version = $null
for ($i = $table.LineNumber; $i -lt $cargoToml.Count; $i++) {
    if ($cargoToml[$i] -match '^\s*\[') { break }
    if ($cargoToml[$i] -match '^\s*version\s*=\s*"(.+)"') { $version = $Matches[1]; break }
}
if (-not $version) { throw "no version in [workspace.package] ($cargoTomlPath)" }

# A tag is part of the artifact identity: an unrelated tag must not let a
# different workspace version through. -SkipCheck remains the explicit local
# trial escape hatch and stamps the result [UNTAGGED].
if (-not $SkipCheck -and $tag -and $tag -ne "v$version") {
    throw "tag '$tag' does not match workspace version 'v$version' - retag or fix Cargo.toml (or pass -SkipCheck)"
}

$stageName = "Editpad-$version"
$zip = Join-Path $root "dist\$stageName-win64.zip"
$shaFile = Join-Path $root "dist\$stageName-sha256.txt"
if (-not $Overwrite) {
    foreach ($artifact in @($zip, $shaFile)) {
        if (Test-Path -LiteralPath $artifact) {
            throw "release artifact already exists: $artifact - pass -Overwrite after checking it"
        }
    }
}
if ($CheckOnly) {
    Write-Host ("== release checks passed: v{0} @ {1} (no build or package) ==" -f $version, $rev)
    exit 0
}

# 1. Build release.
#    出处标签在这里一次算好，同时喂给编译期常量与下面的清单首行——两件事
#    必须来自同一个变量，否则"exe 说的"与"zip 清单说的"可以各说各话。
#    走 -SkipCheck（本地试打包）时 $tag 为空 ⇒ 显式落 [UNTAGGED]，不留隐式痕迹。
$revLabel = if ($rev) { $rev } else { 'unknown' }
$tagLabel = if ($tag) { " (tag $tag)" } else { ' [UNTAGGED]' }
$env:EDITPAD_BUILD = "{0}{1} · release" -f $revLabel, $tagLabel
if (-not $SkipBuild) {
    Write-Host ('== cargo build --locked --release (build stamp: {0}) ==' -f $env:EDITPAD_BUILD)
    # --locked：发布物唯一的构建路径必须与 CI 同口径。Cargo.lock 与清单
    # 不一致时宁可在这里失败，也不让发布物悄悄绕过 [patch.crates-io] 的
    # vendor 补丁（cargo 对未命中的补丁只给一条 warning）。
    & $cargo build --locked --release --manifest-path (Join-Path $root 'Cargo.toml')
    if ($LASTEXITCODE -ne 0) { throw "build failed (exit $LASTEXITCODE)" }
}
$exe = Join-Path $root 'target\release\editpad.exe'
if (-not (Test-Path -LiteralPath $exe)) { throw "missing $exe - build first" }

# 1b. -SkipBuild reuses whatever sits in target/. Warn instead of silently
#     shipping a binary that predates the newest edit.
if ($SkipBuild) {
    $newest = Get-ChildItem -LiteralPath (Join-Path $root 'crates') -Recurse -File -Filter *.rs |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if ($newest -and $newest.LastWriteTime -gt (Get-Item -LiteralPath $exe).LastWriteTime) {
        Write-Warning ("exe is older than {0} - drop -SkipBuild unless reusing it is intended" -f $newest.Name)
    }
}

# 1c. Version-resource sanity check runs BEFORE staging: a resource that fell
#     out of sync (build.rs version injection regressing) must never reach a
#     zip, or a bad package sits in dist/ waiting to be published by mistake.
$vi = (Get-Item -LiteralPath $exe).VersionInfo
if ($vi.ProductName -ne 'Editpad') { throw 'version resource broken (ProductName != Editpad) - check build.rs resource pipeline' }
if ($vi.FileVersion -ne $version) { throw "version resource stale (FileVersion '$($vi.FileVersion)' != workspace version '$version') - check build.rs version injection" }
Write-Host ("version resource: {0} / {1} v{2}" -f $vi.ProductName, $vi.FileDescription, $vi.FileVersion)

# 2. Stage.
$stage = Join-Path $root "dist\$stageName"
if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item -LiteralPath $exe -Destination $stage
Copy-Item -LiteralPath (Join-Path $root 'README.md') -Destination $stage
Copy-Item -LiteralPath (Join-Path $root 'README.en.md') -Destination $stage
Copy-Item -LiteralPath (Join-Path $root 'LICENSE-APACHE') -Destination $stage
Copy-Item -LiteralPath (Join-Path $root 'CHANGELOG.md') -Destination $stage
Copy-Item -LiteralPath (Join-Path $root 'CONTRIBUTING.md') -Destination $stage
# README and manual use relative links. Copy every tracked document they point
# at, plus the screenshot assets, so the extracted zip is self-contained.
$docsStage = Join-Path $stage 'docs'
New-Item -ItemType Directory -Force -Path $docsStage | Out-Null
foreach ($doc in @('manual.md', 'architecture.md', 'accessibility.md', 'release-checklist.md')) {
    $docPath = Join-Path $root "docs\$doc"
    if (-not (Test-Path -LiteralPath $docPath)) { throw "missing documentation file: $docPath" }
    Copy-Item -LiteralPath $docPath -Destination $docsStage
}
$decisions = Join-Path $root 'docs\decisions'
if (-not (Test-Path -LiteralPath $decisions)) { throw "missing documentation directory: $decisions" }
Copy-Item -LiteralPath $decisions -Destination (Join-Path $docsStage 'decisions') -Recurse -Force
$assets = Join-Path $root 'docs\assets'
if (Test-Path -LiteralPath $assets) {
    Copy-Item -LiteralPath $assets -Destination (Join-Path $docsStage 'assets') -Recurse -Force
}

# 3. Zip (top-level folder keeps the archive self-contained on extraction).
if (Test-Path -LiteralPath $zip) {
    if (-not $Overwrite) { throw "release artifact appeared during packaging: $zip - refusing to overwrite" }
    Remove-Item -LiteralPath $zip -Force
}
Compress-Archive -LiteralPath $stage -DestinationPath $zip

# 4. Report.
$zipSha = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
$exeSha = (Get-FileHash -LiteralPath (Join-Path $stage 'editpad.exe') -Algorithm SHA256).Hash
Write-Host ''
Write-Host '== package done =='
Write-Host ("zip     : {0}" -f $zip)
Write-Host ("zip size: {0:N1} MB" -f ((Get-Item -LiteralPath $zip).Length / 1MB))
Write-Host ("zip sha256: {0}" -f $zipSha)
Write-Host ("exe sha256: {0}" -f $exeSha)
Write-Host 'package contents:'
Get-ChildItem -LiteralPath $stage | ForEach-Object { Write-Host ("  {0,-20} {1,10:N0} bytes" -f $_.Name, $_.Length) }

# 5. Checksum manifest: full hashes on disk, ready to paste into release
#    notes. Copying them by hand off the console is how typos get shipped.
if ((Test-Path -LiteralPath $shaFile) -and -not $Overwrite) {
    throw "release checksum appeared during packaging: $shaFile - refusing to overwrite"
}
# $revLabel / $tagLabel 在第 1 步之前算好（同一对值也喂给了 exe 里的
# EDITPAD_BUILD）；这里只是复用，不再各算一遍——走 -SkipCheck 时清单行过去
# 只是「少了 (tag …) 后缀」＝隐式痕迹，事后无法与「忘了打 tag」区分
# （已发生过：产物名/版本串/tag 三者互不对应），所以显式落 [UNTAGGED]。
$shaLines = @(
    ("Editpad {0} @ {1}{2}" -f $version, $revLabel, $tagLabel),
    ("zip  {0}  sha256={1}" -f (Split-Path $zip -Leaf), $zipSha),
    ('exe  editpad.exe           sha256={0}' -f $exeSha)
)
$shaLines | Set-Content -LiteralPath $shaFile -Encoding ASCII
Write-Host ("checksums: {0}" -f $shaFile)

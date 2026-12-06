# SPDX-License-Identifier: Apache-2.0
[CmdletBinding()]
param([Parameter(Mandatory)][ValidateSet('Check', 'Candidate')][string]$Mode)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$repo = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$web = Join-Path $repo 'modern/web'
$manifest = Join-Path $repo 'modern/src-tauri/Cargo.toml'
$npmLock = Join-Path $web 'package-lock.json'
$cargoLock = Join-Path (Split-Path -Parent $manifest) 'Cargo.lock'
$registry = 'registry+https://github.com/rust-lang/crates.io-index'
$target = 'x86_64-pc-windows-msvc'
$toolchain = $env:RUST_TOOLCHAIN
$offlineCargo = @('--manifest-path', $manifest, '--locked', '--offline', '--target', $target)
$feature = 'aitsnap-project-core/legacy-import'
$cacheHit = $env:SNAP_CI_CACHE_HIT -ceq 'true'
$timer = [Diagnostics.Stopwatch]::StartNew()
$logs = Join-Path $env:SNAP_CI_OUTPUT 'logs'
$timings = [ordered]@{}
New-Item -ItemType Directory -Path $logs | Out-Null

function Step([string]$Name, [scriptblock]$Command) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    & $Command 2>&1 | Tee-Object -FilePath (Join-Path $logs "$Name.log") | Out-Host
    $code = $LASTEXITCODE
    $timings[$Name] = $watch.ElapsedMilliseconds
    if ($code -ne 0) { throw "$Name exited with code $code" }
}
function Hash([string]$File) {
    (Get-FileHash -LiteralPath $File -Algorithm SHA256).Hash.ToLowerInvariant()
}
function Assert-CleanSource {
    $tracked = @(git -C $repo status --porcelain=v1 --untracked-files=no)
    if ($LASTEXITCODE -ne 0 -or $tracked.Count) { throw 'Tracked source or locks changed' }
}

$source = (git -C $repo rev-parse HEAD).Trim()
if ($LASTEXITCODE -ne 0 -or $source -cne $env:GITHUB_SHA -or $source -cnotmatch '^[a-f0-9]{40}$') {
    throw 'Checkout does not match the fixed GitHub event SHA'
}
$tree = (git -C $repo rev-parse 'HEAD^{tree}').Trim()
$npmHash = Hash $npmLock
$cargoHash = Hash $cargoLock
Assert-CleanSource
$node = (node --version).Trim()
$npm = (npm --version).Trim()
if ($node -cne "v$env:NODE_VERSION" -or $npm -cne $env:NPM_VERSION) {
    throw "Unexpected frontend toolchain $node / npm $npm"
}
$lock = Get-Content -Raw -LiteralPath $npmLock | ConvertFrom-Json -AsHashtable
foreach ($key in $lock.packages.Keys) {
    if (!$key) { continue }
    $entry = $lock.packages[$key]
    if ($entry.resolved -cnotmatch '^https://registry\.npmjs\.org/[^?#]+\.tgz$' -or
        $entry.integrity -cnotmatch '^sha(512|384|256|1)-[A-Za-z0-9+/=]+$' -or $entry.link) {
        throw "Unexpected npm lock entry $key"
    }
}
$sources = @(Select-String -LiteralPath $cargoLock -Pattern '^source = "([^"]+)"$')
$checksums = @(Select-String -LiteralPath $cargoLock -Pattern '^checksum = "[a-f0-9]{64}"$')
if (!$sources.Count -or $checksums.Count -ne $sources.Count -or
    @($sources | Where-Object { $_.Matches[0].Groups[1].Value -cne $registry }).Count) {
    throw 'Cargo registry inputs are not public and checksum-locked'
}
Step 'rust-toolchain' { rustup toolchain install $toolchain --profile minimal --no-self-update }
$rust = @(rustc "+$toolchain" --version --verbose)
if ($LASTEXITCODE -ne 0 -or !$rust[0].StartsWith("rustc $($toolchain.Split('-')[0]) ") -or "host: $target" -cnotin $rust) {
    throw 'Unexpected Rust version or host target'
}
$rust | Set-Content -LiteralPath (Join-Path $logs 'rust-toolchain.txt') -Encoding utf8
$dependencyStopwatch = [Diagnostics.Stopwatch]::StartNew()
$env:CARGO_REGISTRIES_CRATES_IO_PROTOCOL = 'sparse'
if (!$cacheHit) {
    Step 'npm-public-seed' { npm --prefix $web ci --ignore-scripts --no-audit --no-fund }
    Step 'cargo-public-seed' { cargo "+$toolchain" fetch --manifest-path $manifest --locked --target $target }
}
$env:NPM_CONFIG_OFFLINE = 'true'
$env:CARGO_NET_OFFLINE = 'true'
Step 'npm-offline-install' { npm --prefix $web ci --offline --ignore-scripts --no-audit --no-fund }
$dependencyMs = $dependencyStopwatch.ElapsedMilliseconds
Step 'frontend-build' { npm --prefix $web run build }
Push-Location -LiteralPath $web
try { Step 'frontend-tests' { node --test } }
finally { Pop-Location }
if ($Mode -eq 'Check') {
    Step 'rust-check' { cargo "+$toolchain" check @offlineCargo --workspace --all-targets --features $feature -j 2 }
    Step 'rust-project-tests' { cargo "+$toolchain" test @offlineCargo -p aitsnap-project-core --lib --features legacy-import -j 2 }
    Assert-CleanSource
    return
}

$env:CARGO_ENCODED_RUSTFLAGS = @(
    "--remap-path-prefix=$repo=/src/aitsnap",
    "--remap-path-prefix=$env:CARGO_HOME=/cargo",
    "--remap-path-prefix=$env:CARGO_TARGET_DIR=/target"
) -join [char]31
Step 'rust-build' { cargo "+$toolchain" build @offlineCargo --workspace --release --features $feature -j 2 }
Assert-CleanSource
if ((Hash $npmLock) -ne $npmHash -or (Hash $cargoLock) -ne $cargoHash) {
    throw 'Dependency locks changed during the candidate build'
}
. (Join-Path $PSScriptRoot 'Write-ModernCICandidate.ps1')

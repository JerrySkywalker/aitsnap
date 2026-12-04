# SPDX-License-Identifier: Apache-2.0
$artifacts = Join-Path $env:SNAP_CI_OUTPUT 'artifacts'
$payload = Join-Path $env:SNAP_CI_OUTPUT 'payload'
$licenseRoot = Join-Path $env:SNAP_CI_OUTPUT 'license-files'
$supplementRoot = Join-Path $PSScriptRoot 'licenses'
$provenance = Join-Path $supplementRoot 'supplemental.json'
$supplement = Get-Content -Raw -LiteralPath $provenance | ConvertFrom-Json
New-Item -ItemType Directory -Path $artifacts, $payload, $licenseRoot | Out-Null

function Add-PublicLicenses([string]$Owner, [string]$Root, [string]$Declared) {
    $files = @(Get-ChildItem -LiteralPath $Root -File |
        Where-Object Name -Match '^(LICENSE|LICENCE|COPYING|NOTICE|COPYRIGHT)([._-]|$)')
    if ($Declared) {
        $base = [IO.Path]::GetFullPath($Root) + [IO.Path]::DirectorySeparatorChar
        $path = [IO.Path]::GetFullPath((Join-Path $Root $Declared))
        if (!$path.StartsWith($base, [StringComparison]::OrdinalIgnoreCase)) {
            throw "License path escapes component $Owner"
        }
        $files += Get-Item -LiteralPath $path
    }
    $extra = @($supplement | Where-Object component -CEQ $Owner)
    if (!$files.Count -and !$extra.Count) { throw "Missing public license for $Owner" }
    $folder = New-Item -ItemType Directory -Path (Join-Path $licenseRoot $Owner)
    foreach ($file in ($files | Sort-Object FullName -Unique)) {
        $destination = Join-Path $folder.FullName $file.Name
        if ((Test-Path -LiteralPath $destination) -and (Hash $destination) -ne (Hash $file.FullName)) {
            throw "Conflicting license filenames for $Owner"
        }
        Copy-Item -LiteralPath $file.FullName -Destination $destination
    }
    foreach ($row in $extra) {
        if ($row.sha256 -cnotmatch '^[a-f0-9]{64}$' -or $row.file -cnotmatch '^[A-Za-z0-9._-]+$') {
            throw "Invalid supplemental license metadata for $Owner"
        }
        $file = Join-Path $supplementRoot "$($row.sha256).txt"
        $destination = Join-Path $folder.FullName $row.file
        if ((Hash $file) -ne $row.sha256 -or
            ((Test-Path -LiteralPath $destination) -and (Hash $destination) -ne $row.sha256)) {
            throw "Supplemental license hash mismatch for $Owner"
        }
        Copy-Item -LiteralPath $file -Destination $destination
    }
    [ordered]@{ component = $Owner; files = @(Get-ChildItem -LiteralPath $folder.FullName -File -Name | Sort-Object) }
}

foreach ($name in 'aitsnap-modern.exe', 'aitsnap-legacy-import.exe') {
    $binary = Join-Path $env:CARGO_TARGET_DIR "$target/release/$name"
    $bytes = [IO.File]::ReadAllBytes($binary)
    if ($bytes.Length -lt 64 -or [BitConverter]::ToUInt16($bytes, 0) -ne 0x5a4d) {
        throw "Invalid Windows executable $name"
    }
    $offset = [BitConverter]::ToInt32($bytes, 0x3c)
    if ($offset -lt 64 -or $offset -gt $bytes.Length - 6 -or
        [BitConverter]::ToUInt32($bytes, $offset) -ne 0x4550 -or
        [BitConverter]::ToUInt16($bytes, $offset + 4) -ne 0x8664) {
        throw "Candidate is not x64 PE ($name)"
    }
    $ascii = [Text.Encoding]::ASCII.GetString($bytes)
    foreach ($path in $repo, $env:CARGO_HOME, $env:CARGO_TARGET_DIR) {
        if ($ascii.Contains($path, [StringComparison]::OrdinalIgnoreCase) -or
            $ascii.Contains($path.Replace('\', '/'), [StringComparison]::OrdinalIgnoreCase)) {
            throw "Candidate exposes a runner build path ($name)"
        }
    }
    Copy-Item -LiteralPath $binary -Destination $payload
}
Copy-Item -LiteralPath (Join-Path $repo 'LICENSE') -Destination (Join-Path $payload 'LICENSE.txt')
foreach ($name in 'README.md', 'WORD-REPORTS.md', 'src-tauri/project-core/LEGACY-IMPORT.md') {
    Copy-Item -LiteralPath (Join-Path $repo "modern/$name") -Destination $payload
}

$graph = cargo "+$toolchain" metadata --manifest-path $manifest --locked --offline --format-version 1 --filter-platform $target --features $feature
if ($LASTEXITCODE -ne 0) { throw 'Locked Cargo metadata failed' }
$packages = ($graph -join [Environment]::NewLine | ConvertFrom-Json).packages
$npmBom = npm --prefix $web sbom --sbom-format cyclonedx --omit=dev --package-lock-only --offline
if ($LASTEXITCODE -ne 0) { throw 'Locked npm SBOM failed' }
$npmComponents = @(($npmBom -join [Environment]::NewLine | ConvertFrom-Json).components)
$localCrates = @('aitsnap-modern', 'aitsnap-project-core', 'aitsnap-capture-core')
$licenses = [Collections.Generic.List[object]]::new()
$notices = [Collections.Generic.List[string]]::new()
$notices.Add('Developer QA artifact. The Windows WebView2 and Microsoft VC runtimes are external.')
$notices.Add('Corresponding MPL-2.0 selectors source: https://crates.io/api/v1/crates/selectors/0.41.0/download')
$notices.Add('Upstream selectors source: https://github.com/servo/stylo/tree/34d25f741765a0bdb894f8271852e633299352d8/selectors')
$rustComponents = @(foreach ($package in $packages) {
    if (!$package.source) {
        if ($package.name -cnotin $localCrates) { throw "Unexpected local crate $($package.name)" }
    } else {
        if ($package.source -cne $registry) { throw "Unapproved source for $($package.name)" }
        $owner = "cargo-$($package.name)-$($package.version)"
        $licenses.Add((Add-PublicLicenses $owner (Split-Path -Parent $package.manifest_path) $package.license_file))
        $notices.Add("Cargo $($package.name) $($package.version) $($package.license)")
    }
    $component = [ordered]@{ type = 'library'; name = $package.name; version = $package.version; purl = "pkg:cargo/$($package.name)@$($package.version)" }
    if ($package.license) { $component.licenses = @(@{ expression = $package.license }) }
    $component
})
foreach ($component in $npmComponents) {
    $name = if ($component.group) { "$($component.group)/$($component.name)" } else { $component.name }
    if ($name -cnotmatch '^(?:@[a-z0-9._-]+/)?[a-z0-9._-]+$') { throw "Invalid npm package name $name" }
    $licenses.Add((Add-PublicLicenses "npm-$($name -replace '[@/]', '-')-$($component.version)" (Join-Path $web "node_modules/$name") ''))
    $notices.Add("npm $name $($component.version)")
}
$licenses.ToArray() | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $licenseRoot 'LICENSE-FILES.json') -Encoding utf8
Copy-Item -LiteralPath $provenance -Destination (Join-Path $licenseRoot 'SUPPLEMENTAL-PROVENANCE.json')
$notices | Set-Content -LiteralPath (Join-Path $payload 'THIRD-PARTY-NOTICES.txt') -Encoding utf8
Compress-Archive -Path (Join-Path $licenseRoot '*') -DestinationPath (Join-Path $payload 'THIRD-PARTY-LICENSES.zip') -CompressionLevel Optimal
$version = (Get-Content -Raw -LiteralPath (Join-Path $repo 'modern/src-tauri/tauri.conf.json') | ConvertFrom-Json).version
$sbom = [ordered]@{
    bomFormat = 'CycloneDX'; specVersion = '1.6'; version = 1
    metadata = @{
        component = @{ type = 'application'; name = 'aitsnap-modern'; version = $version; licenses = @(@{ license = @{ id = 'Apache-2.0' } }) }
        properties = @(@{ name = 'ait:source:git'; value = $source })
    }
    components = @($npmComponents + $rustComponents)
}
$sbom | ConvertTo-Json -Depth 30 | Set-Content -LiteralPath (Join-Path $artifacts 'SBOM.cdx.json') -Encoding utf8
$archive = Join-Path $artifacts "aitsnap-modern-$version-windows-x64-ci.zip"
Compress-Archive -Path (Join-Path $payload '*') -DestinationPath $archive -CompressionLevel Optimal
$readback = Join-Path $env:SNAP_CI_OUTPUT 'readback'
Expand-Archive -LiteralPath $archive -DestinationPath $readback
$entries = @(Get-ChildItem -LiteralPath $payload -File | Sort-Object Name)
if (@(Get-ChildItem -LiteralPath $readback -Force).Count -ne $entries.Count) { throw 'Archive member count changed' }
$payloadProof = @(foreach ($entry in $entries) {
    $sha = Hash $entry.FullName
    if ($sha -ne (Hash (Join-Path $readback $entry.Name))) { throw "ZIP member changed $($entry.Name)" }
    @{ name = $entry.Name; sha256 = $sha; bytes = $entry.Length }
})
$receipt = [ordered]@{
    source = $source; tree = $tree; run = $env:GITHUB_RUN_ID; attempt = $env:GITHUB_RUN_ATTEMPT
    image = $env:ImageOS; imageVersion = $env:ImageVersion; target = $target
    node = $node; npm = $npm; rust = $rust[0]
    npmLockSha256 = $npmHash; cargoLockSha256 = $cargoHash
    cacheProfile = $env:SNAP_CI_CACHE_PROFILE; cacheKey = $env:SNAP_CI_CACHE_KEY; cacheHit = $cacheHit; dependencyMilliseconds = $dependencyMs
    cacheRestoreThroughPackagingMilliseconds = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() - [long]$env:SNAP_CI_START
    scriptMilliseconds = $timer.ElapsedMilliseconds; stepsMilliseconds = $timings
    sbomComponents = $sbom.components.Count; licenseGroups = $licenses.Count; payload = $payloadProof
    qualification = 'Developer QA artifact pending native Windows Q2 and release qualification.'
}
$receipt | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath (Join-Path $artifacts 'BUILD-RECEIPT.json') -Encoding utf8
Get-ChildItem -LiteralPath $artifacts -File | Sort-Object Name |
    ForEach-Object { "$(Hash $_.FullName)  $($_.Name)" } |
    Set-Content -LiteralPath (Join-Path $artifacts 'SHA256SUMS.txt') -Encoding utf8
Write-Output "Candidate $source verified. Cache hit $cacheHit. Archive $(Hash $archive)."
Write-Output ("CI measurement: profile={0} cache-hit={1} dependency-ms={2} cache-and-build-ms={3}" -f $receipt.cacheProfile, $receipt.cacheHit, $receipt.dependencyMilliseconds, $receipt.cacheRestoreThroughPackagingMilliseconds)

param([string]$Report)

$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '../..')
$manifest = Join-Path $PSScriptRoot 'Cargo.toml'
$cli = Join-Path $root 'tools/cli/Cargo.toml'
$target = (cargo metadata --no-deps --format-version 1 --manifest-path $manifest | ConvertFrom-Json).target_directory
if ($LASTEXITCODE -or -not $target) { throw 'Could not resolve the routing Cargo target directory' }
$bindgen = (Get-Command wasm-bindgen -CommandType Application | Select-Object -First 1).Source

foreach ($kind in 'split', 'mono') {
    $output = Join-Path $target "routing-$kind"
    $buildArguments = @('build', '--release', '--manifest-path', $manifest, '--build-root', $output, '--bindgen', $bindgen)
    if ($kind -eq 'split') { $buildArguments += '--split' }
    cargo run --locked --manifest-path $cli --example bootstrap -- @buildArguments
    if ($LASTEXITCODE) { throw "Routing $kind Web build failed" }
    cargo run --locked --manifest-path $manifest --features ssr --bin routing-ssr -- (Join-Path $output 'web-release')
    if ($LASTEXITCODE) { throw "Routing $kind SSR fixture failed" }
}

$result = node (Join-Path $PSScriptRoot 'split-browser.cjs') (Join-Path $target 'routing-split/web-release') (Join-Path $target 'routing-mono/web-release')
if ($LASTEXITCODE) { throw 'Routing split browser acceptance failed' }
if ($Report) {
    $result | Set-Content -LiteralPath $Report -Encoding utf8
}
$result

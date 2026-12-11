param(
    [string]$BuildRoot = "$PSScriptRoot/../../target/verification/glory-semantic-ui",
    [string]$Bindgen = 'wasm-bindgen',
    [switch]$Verify
)

$ErrorActionPreference = 'Stop'
$BuildRoot = [IO.Path]::GetFullPath($BuildRoot)
$previousSite = $env:GLORY_ISLAND_SITE
try {
    $manifest = [IO.Path]::GetFullPath("$PSScriptRoot/../../examples/display-web/Cargo.toml")
    $metadata = cargo metadata --locked --manifest-path $manifest --no-deps --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Cannot resolve island fixture target directory' }
    $env:GLORY_ISLAND_SITE = "$BuildRoot/island-readiness-site"
    New-Item -ItemType Directory -Force $env:GLORY_ISLAND_SITE | Out-Null
    cargo build --locked --manifest-path $manifest --bin island-readiness --target wasm32-unknown-unknown
    if ($LASTEXITCODE -ne 0) { throw 'Island WASM fixture failed' }
    if ((& $Bindgen --version).Trim() -ne 'wasm-bindgen 0.2.130') { throw 'Expected wasm-bindgen 0.2.130' }
    & $Bindgen "$($metadata.target_directory)/wasm32-unknown-unknown/debug/island-readiness.wasm" --target web --out-dir $env:GLORY_ISLAND_SITE --out-name app
    if ($LASTEXITCODE -ne 0) { throw 'Island bindgen failed' }
    if ($Verify) {
        node "$PSScriptRoot/../../examples/display-web/island-readiness-acceptance.cjs"
        if ($LASTEXITCODE -ne 0) { throw 'Island browser acceptance failed' }
    }
    Write-Output "Island readiness fixture: $env:GLORY_ISLAND_SITE"
} finally {
    $env:GLORY_ISLAND_SITE = $previousSite
}

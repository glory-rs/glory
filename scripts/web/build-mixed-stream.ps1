param(
 [string]$BuildRoot="$PSScriptRoot/../../target/verification/glory-semantic-ui",
 [string]$Bindgen='wasm-bindgen',
 [switch]$Verify
)
. "$PSScriptRoot/../ci/local-build-paths.ps1"

$ErrorActionPreference='Stop'
$BuildRoot=[IO.Path]::GetFullPath($BuildRoot)
$saved=@{}
foreach($key in @('GLORY_MIXED_STREAM_SITE','GLORY_MIXED_STREAM_BIN')){$saved[$key]=[Environment]::GetEnvironmentVariable($key,'Process')}
try {
 $manifest=[IO.Path]::GetFullPath("$PSScriptRoot/../../examples/display-web/Cargo.toml")
 $target=Get-NormalCargoTarget -ManifestPath $manifest
 $site="$BuildRoot/mixed-stream-site";New-Item -ItemType Directory -Force -Path $site|Out-Null
 Push-Location (Split-Path -Parent $manifest)
 try {
  cargo build --locked --bin mixed-stream-ssr
  if($LASTEXITCODE -ne 0){throw 'Stream server build failed'}
  cargo build --locked --bin mixed-stream-web --target wasm32-unknown-unknown
  if($LASTEXITCODE -ne 0){throw 'Stream hydration build failed'}
 } finally {Pop-Location}
 if((& $Bindgen --version).Trim() -ne 'wasm-bindgen 0.2.130'){throw 'Expected pinned bindgen 0.2.130'}
 & $Bindgen "$target/wasm32-unknown-unknown/debug/mixed-stream-web.wasm" --target web --out-dir $site --out-name app
 if($LASTEXITCODE -ne 0){throw 'Bindgen failed'}
 if($Verify){$env:GLORY_MIXED_STREAM_SITE=$site;$env:GLORY_MIXED_STREAM_BIN="$target/debug/mixed-stream-ssr.exe";node "$PSScriptRoot/../../examples/display-web/mixed-stream-acceptance.cjs";if($LASTEXITCODE -ne 0){throw 'Mixed stream acceptance failed'}}
 Write-Output "Mixed stream fixture: $site"
} finally {foreach($key in $saved.Keys){[Environment]::SetEnvironmentVariable($key,$saved[$key],'Process')}}

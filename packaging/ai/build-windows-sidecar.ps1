# Build the Windows vpaint-ai-sidecar.exe with embedded ONNX Runtime 1.32.0 CPU.
# Downloads the official Microsoft onnxruntime-win-x64-1.32.0.zip into a local cache
# and outputs dist/vpaint-ai-sidecar-windows-x86_64.exe (+ .sha256).
$ErrorActionPreference = 'Stop'

$Root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
$Cache = if ($env:VPAINT_AI_CACHE) { $env:VPAINT_AI_CACHE } else { Join-Path $env:TEMP 'vpaint-ai-fetch' }
$Dist = Join-Path $Root 'dist'
$OrtVer = '1.32.0'
$OrtName = "onnxruntime-win-x64-$OrtVer"
$OrtZip = Join-Path $Cache "$OrtName.zip"
$OrtRoot = Join-Path (Join-Path $Cache 'ort') $OrtName
$OrtUrl = "https://github.com/microsoft/onnxruntime/releases/download/v$OrtVer/$OrtName.zip"

New-Item -ItemType Directory -Force -Path $Cache, $Dist | Out-Null

if (-not (Test-Path -LiteralPath $OrtZip)) {
    Write-Host "Downloading $OrtUrl"
    Invoke-WebRequest -Uri $OrtUrl -OutFile "$OrtZip.partial"
    Move-Item -LiteralPath "$OrtZip.partial" -Destination $OrtZip -Force
}

if (-not (Test-Path -LiteralPath (Join-Path $OrtRoot 'lib\onnxruntime.dll'))) {
    New-Item -ItemType Directory -Force -Path (Join-Path $Cache 'ort') | Out-Null
    Expand-Archive -LiteralPath $OrtZip -DestinationPath (Join-Path $Cache 'ort') -Force
}

$env:ORT_ROOT = $OrtRoot
Write-Host "Building vpaint-ai-sidecar.exe with embedded ONNX Runtime $OrtVer (ORT_ROOT=$OrtRoot)"
cargo build --release --manifest-path (Join-Path $Root 'Cargo.toml') -p vpaint-ai-sidecar --features ort
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}

$Built = Join-Path $Root 'target\release\vpaint-ai-sidecar.exe'
$OutExe = Join-Path $Dist 'vpaint-ai-sidecar-windows-x86_64.exe'
Copy-Item -LiteralPath $Built -Destination $OutExe -Force

$Hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $OutExe).Hash.ToLowerInvariant()
"$Hash  vpaint-ai-sidecar-windows-x86_64.exe" | Set-Content -Encoding ascii "$OutExe.sha256"
Write-Host "Built $OutExe (sha256=$Hash)"

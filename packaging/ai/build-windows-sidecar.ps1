# Build the Windows vpaint-ai-sidecar.exe with embedded ONNX Runtime 1.32.0.
# Default: official Microsoft onnxruntime-win-x64-1.32.0.zip (CPU, runs everywhere).
# Pass -DirectML to build against Microsoft.ML.OnnxRuntime.DirectML NuGet for
# hardware-accelerated GPU inference on any DX12 GPU (NVIDIA, AMD, Intel) with
# automatic CPU fallback.
param(
    [switch]$DirectML
)

$ErrorActionPreference = 'Stop'

$Root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
$Cache = if ($env:VPAINT_AI_CACHE) { $env:VPAINT_AI_CACHE } else { Join-Path $env:TEMP 'vpaint-ai-fetch' }
$Dist = Join-Path $Root 'dist'
$OrtVer = '1.32.0'

New-Item -ItemType Directory -Force -Path $Cache, $Dist | Out-Null

if ($DirectML) {
    $PkgName = "microsoft.ml.onnxruntime.directml.$OrtVer"
    $Nupkg = Join-Path $Cache "$PkgName.zip"
    $OrtRoot = Join-Path (Join-Path $Cache 'ort') $PkgName
    $Url = "https://www.nuget.org/api/v2/package/Microsoft.ML.OnnxRuntime.DirectML/$OrtVer"

    if (-not (Test-Path -LiteralPath $Nupkg)) {
        Write-Host "Downloading DirectML NuGet package $Url"
        Invoke-WebRequest -Uri $Url -OutFile "$Nupkg.partial"
        Move-Item -LiteralPath "$Nupkg.partial" -Destination $Nupkg -Force
    }

    if (-not (Test-Path -LiteralPath (Join-Path $OrtRoot 'lib\onnxruntime.dll'))) {
        $RawDir = Join-Path (Join-Path $Cache 'ort') "$PkgName-raw"
        Expand-Archive -LiteralPath $Nupkg -DestinationPath $RawDir -Force
        New-Item -ItemType Directory -Force -Path (Join-Path $OrtRoot 'include'), (Join-Path $OrtRoot 'lib') | Out-Null
        Copy-Item -Path (Join-Path $RawDir 'build\native\include\*') -Destination (Join-Path $OrtRoot 'include') -Recurse -Force
        Copy-Item -Path (Join-Path $RawDir 'runtimes\win-x64\native\onnxruntime.dll') -Destination (Join-Path $OrtRoot 'lib\onnxruntime.dll') -Force
    }
} else {
    $OrtName = "onnxruntime-win-x64-$OrtVer"
    $OrtZip = Join-Path $Cache "$OrtName.zip"
    $OrtRoot = Join-Path (Join-Path $Cache 'ort') $OrtName
    $OrtUrl = "https://github.com/microsoft/onnxruntime/releases/download/v$OrtVer/$OrtName.zip"

    if (-not (Test-Path -LiteralPath $OrtZip)) {
        Write-Host "Downloading $OrtUrl"
        Invoke-WebRequest -Uri $OrtUrl -OutFile "$OrtZip.partial"
        Move-Item -LiteralPath "$OrtZip.partial" -Destination $OrtZip -Force
    }

    if (-not (Test-Path -LiteralPath (Join-Path $OrtRoot 'lib\onnxruntime.dll'))) {
        New-Item -ItemType Directory -Force -Path (Join-Path $Cache 'ort') | Out-Null
        Expand-Archive -LiteralPath $OrtZip -DestinationPath (Join-Path $Cache 'ort') -Force
    }
}

$env:ORT_ROOT = $OrtRoot
Write-Host "Building vpaint-ai-sidecar.exe with embedded ONNX Runtime $OrtVer (DirectML=$DirectML, ORT_ROOT=$OrtRoot)"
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

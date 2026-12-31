#!/bin/sh
# Build the vpaint AI sidecar executable and local-import packs.
# Does not commit, push, or install into the user data directory.
# Weights and the ONNX Runtime archive are downloaded only into the cache
# and copied into dist/, which is gitignored.
set -eu

root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
cache=${VPAINT_AI_CACHE:-/tmp/vpaint-ai-fetch}
dist=$root/dist
sources=$root/packaging/ai/sources.json
ort_ver=1.32.0
ort_tar=$cache/onnxruntime-linux-x64-${ort_ver}.tgz
ort_root=$cache/ort/onnxruntime-linux-x64-${ort_ver}

need() {
  command -v "$1" >/dev/null 2>&1 || {
    echo "missing $1" >&2
    exit 1
  }
}
need curl
need sha256sum
need tar
need cargo

mkdir -p "$cache" "$dist"

fetch() {
  url=$1
  dest=$2
  expect=$3
  bytes=$4
  if [ -f "$dest" ]; then
    got=$(sha256sum "$dest" | awk '{print $1}')
    if [ "$got" = "$expect" ]; then
      echo "cache ok $dest"
      return
    fi
    echo "checksum mismatch, re-downloading $dest" >&2
  fi
  echo "download $url"
  curl -fL --retry 3 -o "$dest.partial" "$url"
  mv "$dest.partial" "$dest"
  got=$(sha256sum "$dest" | awk '{print $1}')
  size=$(wc -c < "$dest" | tr -d ' ')
  if [ "$got" != "$expect" ] || [ "$size" != "$bytes" ]; then
    echo "refusing $dest sha=$got size=$size" >&2
    exit 1
  fi
}

fetch \
  "https://github.com/microsoft/onnxruntime/releases/download/v${ort_ver}/onnxruntime-linux-x64-${ort_ver}.tgz" \
  "$ort_tar" \
  "bb169b7e374731730d2ae406fb39de7be4b315f413a9132efe896261c31bb503" \
  "13425244"
fetch \
  "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-migan.onnx" \
  "$cache/migan_pipeline_v2.onnx" \
  "6f1f3530a1a2324b19752018ce756088b07973cda8d7d890034ace5c8a48c40b" \
  "28079181"
fetch \
  "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-u2net.onnx" \
  "$cache/u2net.onnx" \
  "8d10d2f3bb75ae3b6d527c77944fc5e7dcd94b29809d47a739a7a728a912b491" \
  "175997641"

mkdir -p "$cache/ort"
if [ ! -f "$ort_root/lib/libonnxruntime.so.1.32.0" ]; then
  tar -xzf "$ort_tar" -C "$cache/ort"
fi

echo "build sidecar (CPU ONNX Runtime embedded, not linked into vpaint-app)"
ORT_ROOT=$ort_root cargo build --release --manifest-path "$root/Cargo.toml" -p vpaint-ai-sidecar --features ort

built=$root/target/release/vpaint-ai-sidecar
runtime=$dist/vpaint-ai-runtime-linux-x86_64
rm -rf "$runtime"
mkdir -p "$runtime/licenses"
cp "$built" "$runtime/sidecar"
cp "$built" "$runtime/vpaint-ai-sidecar"
chmod 755 "$runtime/sidecar" "$runtime/vpaint-ai-sidecar"
tar -xOf "$ort_tar" "onnxruntime-linux-x64-${ort_ver}/LICENSE" > "$runtime/licenses/onnxruntime-LICENSE"
tar -xOf "$ort_tar" "onnxruntime-linux-x64-${ort_ver}/ThirdPartyNotices.txt" > "$runtime/licenses/onnxruntime-ThirdPartyNotices.txt"
cp "$root/packaging/ai/licenses/migan-LICENSE-WEIGHTS" "$runtime/licenses/migan-LICENSE-WEIGHTS"
if [ ! -s "$cache/U-2-Net-LICENSE" ]; then
  curl -fL --retry 3 -o "$cache/U-2-Net-LICENSE" \
    "https://raw.githubusercontent.com/xuebinqin/U-2-Net/master/LICENSE"
fi
if ! grep -q "Apache License" "$cache/U-2-Net-LICENSE"; then
  echo "U-2-Net LICENSE download did not look like Apache-2.0" >&2
  exit 1
fi
cp "$cache/U-2-Net-LICENSE" "$runtime/licenses/U-2-Net-LICENSE"
cat > "$runtime/README.txt" << 'EOF'
vpaint AI sidecar runtime pack — CPU only.

This directory is a local-import pack. It is not installed by this script.
The editor does not link this binary. GPU is not used.

Installer entry (single file, matches registry id cpu-sidecar, entry sidecar):
  sidecar
Program path after import:
  $XDG_DATA_HOME/vpaint/ai/runtimes/cpu-sidecar/<version>/sidecar
On first run the binary extracts libonnxruntime.so.1.32.0 beside itself
(or into $XDG_CACHE_HOME/vpaint/ort if that directory is not writable).

Do not point the editor at the upstream ONNX Runtime tarball. That archive
is a library, not an --effect process.

argv:
  sidecar --effect inpaint|matte --input <png> --output <png> --model <file> [--mask <png>]
inpaint requires --mask. White/luma (or alpha-only) non-zero = erase.
matte ignores --mask and writes same-size RGBA (original RGB, matte alpha).
EOF

migan=$dist/vpaint-ai-model-migan
u2net=$dist/vpaint-ai-model-u2net
rm -rf "$migan" "$u2net"
mkdir -p "$migan" "$u2net"
cp "$cache/migan_pipeline_v2.onnx" "$migan/model.bin"
cp "$cache/u2net.onnx" "$u2net/model.bin"
cp "$root/packaging/ai/licenses/migan-LICENSE-WEIGHTS" "$migan/LICENSE-WEIGHTS"
cp "$cache/U-2-Net-LICENSE" "$u2net/LICENSE"
cat > "$migan/ATTRIBUTION.txt" << 'EOF'
MI-GAN pipeline ONNX for Object Eraser.
Copyright (c) 2024 Picsart AI Research (PAIR). MIT. See LICENSE-WEIGHTS.
Source: https://github.com/Picsart-AI-Research/MI-GAN
File: https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-migan.onnx
Installer entry name: model.bin
EOF
cat > "$u2net/ATTRIBUTION.txt" << 'EOF'
U²-Net ONNX for Remove Background.
Xuebin Qin et al., Apache-2.0. See LICENSE.
Source repo: https://github.com/xuebinqin/U-2-Net
ONNX redistribution: https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-u2net.onnx
Installer entry name: model.bin
EOF

hash_file() {
  sha256sum "$1" | awk '{print $1}'
}
size_file() {
  wc -c < "$1" | tr -d ' '
}

sidecar_sha=$(hash_file "$runtime/sidecar")
sidecar_size=$(size_file "$runtime/sidecar")
migan_sha=$(hash_file "$migan/model.bin")
migan_size=$(size_file "$migan/model.bin")
u2_sha=$(hash_file "$u2net/model.bin")
u2_size=$(size_file "$u2net/model.bin")

python3 - "$dist/vpaint-ai-release-index.json" "$sources" "$sidecar_size" "$sidecar_sha" "$migan_size" "$migan_sha" "$u2_size" "$u2_sha" "$runtime/sidecar" "$migan/model.bin" "$u2net/model.bin" << 'PY'
import json, sys
out, sources, sidecar_size, sidecar_sha, migan_size, migan_sha, u2_size, u2_sha, sidecar, migan, u2net = sys.argv[1:]
index = {
  "device": "cpu",
  "gpu_used": False,
  "provider": "CPUExecutionProvider",
  "ort_version": "1.32.0",
  "note": "Runtime is published as a GitHub release asset; model URLs are the verified upstream files. Weights are not in git.",
  "installer": {
    "ai_dir": "${XDG_DATA_HOME:-$HOME/.local/share}/vpaint/ai",
    "runtime_id": "cpu-sidecar",
    "runtime_entry": "sidecar",
    "runtime_program": "runtimes/cpu-sidecar/<version>/sidecar",
    "inpaint_model_id": "migan",
    "matte_model_id": "u2net",
    "model_entry": "model.bin",
    "inpaint_model": "models/migan/<version>/model.bin",
    "matte_model": "models/u2net/<version>/model.bin"
  },
  "assets": [
    {
      "id": "cpu-sidecar",
      "kind": "runtime",
      "import_file": sidecar,
      "bytes": int(sidecar_size),
      "sha256": sidecar_sha,
      "https_url": "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-sidecar-linux-x86_64",
      "entry": "sidecar",
      "license": "GPL-2.0-or-later",
      "bundled_runtime_license": "MIT",
      "min_vram_mb": 0,
      "note": "Single executable. Embeds ONNX Runtime 1.32 CPU and dlopens it after extract. Not the upstream tarball."
    },
    {
      "id": "migan",
      "kind": "model",
      "task": "inpaint",
      "import_file": migan,
      "bytes": int(migan_size),
      "sha256": migan_sha,
      "https_url": "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-migan.onnx",
      "entry": "model.bin",
      "license": "MIT",
      "runtime_id": "cpu-sidecar"
    },
    {
      "id": "u2net",
      "kind": "model",
      "task": "matte",
      "import_file": u2net,
      "bytes": int(u2_size),
      "sha256": u2_sha,
      "https_url": "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-u2net.onnx",
      "entry": "model.bin",
      "license": "Apache-2.0",
      "runtime_id": "cpu-sidecar"
    }
  ],
  "upstream": json.load(open(sources))
}
with open(out, "w") as fh:
    json.dump(index, fh, indent=2)
    fh.write("\n")
PY
echo "sidecar $sidecar_size $sidecar_sha"
echo "migan   $migan_size $migan_sha"
echo "u2net   $u2_size $u2_sha"
echo "index   $dist/vpaint-ai-release-index.json"
exit 0

cat > "$dist/vpaint-ai-release-index.json" << EOF
{
  "device": "cpu",
  "gpu_used": false,
  "provider": "CPUExecutionProvider",
  "ort_version": "1.32.0",
  "note": "Runtime is published as a GitHub release asset; model URLs are the verified upstream files. Weights are not in git.",
  "installer": {
    "ai_dir": "\${XDG_DATA_HOME:-\$HOME/.local/share}/vpaint/ai",
    "runtime_id": "cpu-sidecar",
    "runtime_entry": "sidecar",
    "runtime_program": "runtimes/cpu-sidecar/<version>/sidecar",
    "inpaint_model_id": "migan",
    "matte_model_id": "u2net",
    "model_entry": "model.bin",
    "inpaint_model": "models/migan/<version>/model.bin",
    "matte_model": "models/u2net/<version>/model.bin"
  },
  "assets": [
    {
      "id": "cpu-sidecar",
      "kind": "runtime",
      "import_file": "$runtime/sidecar",
      "bytes": $sidecar_size,
      "sha256": "$sidecar_sha",
      "https_url": null,
      "entry": "sidecar",
      "license": "GPL-2.0-or-later",
      "bundled_runtime_license": "MIT",
      "min_vram_mb": 0,
      "note": "Single executable. Embeds ONNX Runtime 1.32 CPU and dlopens it after extract. Not the upstream tarball."
    },
    {
      "id": "migan",
      "kind": "model",
      "task": "inpaint",
      "import_file": "$migan/model.bin",
      "bytes": $migan_size,
      "sha256": "$migan_sha",
      "https_url": "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-migan.onnx",
      "entry": "model.bin",
      "license": "MIT",
      "runtime_id": "cpu-sidecar"
    },
    {
      "id": "u2net",
      "kind": "model",
      "task": "matte",
      "import_file": "$u2net/model.bin",
      "bytes": $u2_size,
      "sha256": "$u2_sha",
      "https_url": "https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-model-u2net.onnx",
      "entry": "model.bin",
      "license": "Apache-2.0",
      "runtime_id": "cpu-sidecar"
    }
  ],
  "upstream": $sources
}
EOF

echo "sidecar $sidecar_size $sidecar_sha"
echo "migan   $migan_size $migan_sha"
echo "u2net   $u2_size $u2_sha"
echo "index   $dist/vpaint-ai-release-index.json"

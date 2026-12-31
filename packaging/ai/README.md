# AI sidecar packs

CPU-only external process for Object Eraser (`inpaint`) and Remove Background (`matte`). The editor does not link this binary or ONNX Runtime. GPU is not used.

Build, without committing weights:

```sh
packaging/ai/build-packs.sh
```

The script checks the SHA-256 values in `sources.json`, builds `vpaint-ai-sidecar --features ort`, and writes gitignored packs under `dist/`.

## What the installer imports

`install_bytes` stores one file at `entry`. Do not import the upstream ONNX Runtime tarball: that archive is a library, not an `--effect` process.

| Pack | Import this file | Registry id | Entry | After install |
|---|---|---|---|---|
| Runtime | `dist/vpaint-ai-runtime-linux-x86_64/sidecar` | `cpu-sidecar` | `sidecar` | `$AI/runtimes/cpu-sidecar/<version>/sidecar` |
| Object Eraser | `dist/vpaint-ai-model-migan/model.bin` | `migan` | `model.bin` | `$AI/models/migan/<version>/model.bin` |
| Remove Background | `dist/vpaint-ai-model-u2net/model.bin` | `u2net` | `model.bin` | `$AI/models/u2net/<version>/model.bin` |

`$AI` is `$XDG_DATA_HOME/vpaint/ai` or `~/.local/share/vpaint/ai`. The runtime binary is published as `https://github.com/4h2u/under_ur_spell/releases/download/models/vpaint-ai-sidecar-linux-x86_64`; model packs use their verified upstream URLs. Hashes and sizes are in `dist/vpaint-ai-release-index.json` after the build.

On first run the executable extracts `libonnxruntime.so.1.32.0` beside itself, or into `$XDG_CACHE_HOME/vpaint/ort` if that directory is not writable.

## argv

```text
sidecar --effect inpaint|matte --input <png> --output <png> --model <file> [--mask <png>] [--device auto|gpu|cpu]
```

- `--device auto` (default): uses ncnn-vulkan GPU when `--model` is an ncnn `.param` (with sibling `.bin`) and a Vulkan GPU is available; falls back to CPU if no Vulkan GPU is present. Uses ONNX Runtime CPU for `.onnx` models.
- `--device gpu`: requires Vulkan GPU (fails explicitly on `.onnx` or fixture models; never fakes GPU use).
- `--device cpu`: forces CPU execution.

`inpaint` requires `--mask`. Non-zero coverage is the region to erase (`--mask-polarity erase`, the default). White RGB is the hole. An alpha-only mask (RGB 0, alpha = coverage) is detected. `--mask-polarity known` is the official MI-GAN convention (255 = keep). `matte` ignores `--mask` and writes a same-size RGBA PNG: original RGB, alpha = subject. A size mismatch is an error. Inference does not use the network or a shell.

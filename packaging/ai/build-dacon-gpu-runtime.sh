#!/usr/bin/env bash
# Build (or locally install) a high-performance DACoN runtime pack with
# optimized scripts/dacon_sidecar.py and PyTorch (CPU, NVIDIA CUDA, or AMD ROCm).
#
# Usage:
#   packaging/ai/build-dacon-gpu-runtime.sh --backend cuda --install-local
#   packaging/ai/build-dacon-gpu-runtime.sh --backend rocm --install-local
#   packaging/ai/build-dacon-gpu-runtime.sh --backend cpu  --install-local
#   packaging/ai/build-dacon-gpu-runtime.sh --backend cuda --pack
set -euo pipefail

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd -P)
BACKEND="cuda"
INSTALL_LOCAL=0
PACK=0
VERSION="1.4"
AI_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/vpaint/ai"

usage() {
    cat <<USAGE
Usage: $0 [--backend cuda|rocm|cpu] [--install-local] [--pack] [--version VER]

  --backend MODE   PyTorch wheel backend: cuda (NVIDIA cu124), rocm (AMD rocm6.2), or cpu.
  --install-local  Install directly into \$XDG_DATA_HOME/vpaint/ai/runtimes/dacon-sidecar/
                   (updates existing installed dacon-sidecar runtime in-place).
  --pack           Build dist/vpaint-ai-runtime-dacon-v<VER>-<backend>-linux-x86_64.tar.gz (+ .sha256).
  --version VER    Runtime version label (default: $VERSION).
USAGE
}

while [ $# -gt 0 ]; do
    case "$1" in
        --backend)
            BACKEND="${2:-}"
            shift 2
            ;;
        --install-local)
            INSTALL_LOCAL=1
            shift
            ;;
        --pack)
            PACK=1
            shift
            ;;
        --version)
            VERSION="${2:-}"
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "Unknown argument: $1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

if [ "$INSTALL_LOCAL" -eq 0 ] && [ "$PACK" -eq 0 ]; then
    INSTALL_LOCAL=1
fi

case "$BACKEND" in
    cuda)
        TORCH_INDEX="https://download.pytorch.org/whl/cu124"
        ;;
    rocm)
        TORCH_INDEX="https://download.pytorch.org/whl/rocm6.2"
        ;;
    cpu)
        TORCH_INDEX="https://download.pytorch.org/whl/cpu"
        ;;
    *)
        echo "Unsupported --backend '$BACKEND' (expected cuda, rocm, or cpu)." >&2
        exit 2
        ;;
esac

command -v python3 >/dev/null 2>&1 || { echo "python3 is required." >&2; exit 1; }
command -v git >/dev/null 2>&1 || { echo "git is required." >&2; exit 1; }

CACHE="${VPAINT_AI_CACHE:-/tmp/vpaint-dacon-build}"
STAGE="$CACHE/stage-${BACKEND}"
DIST="$ROOT/dist"
mkdir -p "$CACHE" "$DIST"

rm -rf "$STAGE"
mkdir -p "$STAGE/site"

echo "[dacon] Cloning kzmngt/DACoN..."
if [ -d "$CACHE/dacon_repo/.git" ]; then
    git -C "$CACHE/dacon_repo" fetch --depth 1 origin
    git -C "$CACHE/dacon_repo" reset --hard FETCH_HEAD
else
    git clone --depth 1 https://github.com/kzmngt/DACoN.git "$CACHE/dacon_repo"
fi
cp -a "$CACHE/dacon_repo" "$STAGE/dacon_repo"
rm -rf "$STAGE/dacon_repo/.git"

echo "[dacon] Installing Python packages (backend=$BACKEND, index=$TORCH_INDEX)..."
python3 -m pip install \
    --target "$STAGE/site" \
    --upgrade \
    --index-url "$TORCH_INDEX" \
    --extra-index-url "https://pypi.org/simple" \
    torch torchvision numpy pillow scipy pyyaml

cp "$ROOT/scripts/dacon_sidecar.py" "$STAGE/dacon_sidecar.py"
chmod 755 "$STAGE/dacon_sidecar.py"

cat > "$STAGE/dacon-sidecar" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
export PYTHONPATH="$HERE/site${PYTHONPATH:+:$PYTHONPATH}"
export TORCH_HOME="${XDG_CACHE_HOME:-$HOME/.cache}/vpaint/dacon"
export DACON_REPO="$HERE/dacon_repo"
exec python3 "$HERE/dacon_sidecar.py" "$@"
EOF
chmod 755 "$STAGE/dacon-sidecar"

if [ "$INSTALL_LOCAL" -eq 1 ]; then
    # Update existing installed dacon-sidecar version dir if present so the
    # editor's installed registry picks it up immediately.
    TARGET_BASE="$AI_DIR/runtimes/dacon-sidecar"
    TARGET_DIR=""
    if [ -d "$TARGET_BASE" ]; then
        EXISTING=$(find "$TARGET_BASE" -mindepth 1 -maxdepth 1 -type d | sort -V | tail -n 1 || true)
        if [ -n "$EXISTING" ]; then
            TARGET_DIR="$EXISTING"
        fi
    fi
    if [ -z "$TARGET_DIR" ]; then
        TARGET_DIR="$TARGET_BASE/$VERSION"
    fi
    echo "[dacon] Installing runtime ($BACKEND) into $TARGET_DIR..."
    mkdir -p "$TARGET_DIR"
    rm -rf "$TARGET_DIR/site" "$TARGET_DIR/dacon_repo"
    cp -a "$STAGE/site" "$TARGET_DIR/site"
    cp -a "$STAGE/dacon_repo" "$TARGET_DIR/dacon_repo"
    cp "$STAGE/dacon_sidecar.py" "$TARGET_DIR/dacon_sidecar.py"
    cp "$STAGE/dacon-sidecar" "$TARGET_DIR/dacon-sidecar"
    chmod 755 "$TARGET_DIR/dacon-sidecar" "$TARGET_DIR/dacon_sidecar.py"
    echo "[dacon] Local install complete: $TARGET_DIR/dacon-sidecar"
fi

if [ "$PACK" -eq 1 ]; then
    OUT_TAR="$DIST/vpaint-ai-runtime-dacon-v${VERSION}-${BACKEND}-linux-x86_64.tar.gz"
    echo "[dacon] Packing $OUT_TAR..."
    tar -C "$STAGE" -czf "$OUT_TAR" dacon-sidecar dacon_sidecar.py dacon_repo site
    sha256sum "$OUT_TAR" | awk '{print $1 "  " $2}' > "${OUT_TAR}.sha256"
    SIZE=$(wc -c < "$OUT_TAR" | tr -d ' ')
    SHA=$(awk '{print $1}' "${OUT_TAR}.sha256")
    echo "[dacon] Packed $OUT_TAR (bytes=$SIZE sha256=$SHA)"
fi

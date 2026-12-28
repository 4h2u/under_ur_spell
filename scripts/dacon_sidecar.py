#!/usr/bin/env python3
"""Standalone DACoN reference-based anime paint bucket colorization sidecar.

Supports single-shot CLI (--input/--reference/--output/--model) and persistent
JSON-lines daemon mode (--serve --model <path>) to keep PyTorch + DINOv2 +
DACoN weights warm across repeated applies.
"""
import argparse
import json
import os
import shutil
import sys
import tempfile
import time
from pathlib import Path
from PIL import Image


def extract_line_from_ref(ref_img: Image.Image) -> Image.Image:
    """Create a binary-like RGBA line image from a colored reference image."""
    gray = ref_img.convert("L")
    return gray.point(lambda p: 0 if p < 80 else 255).convert("RGBA")


def run_once(
    in_path: Path,
    ref_path: Path,
    out_path: Path,
    model_path: Path,
    repo_path: Path,
    cached_state: dict | None = None,
) -> dict:
    t0 = time.perf_counter()
    in_path = in_path.resolve()
    ref_path = ref_path.resolve()
    out_path = out_path.resolve()
    model_path = model_path.resolve()
    repo_path = repo_path.resolve()

    if not in_path.is_file():
        raise FileNotFoundError(f"missing input {in_path}")
    if not ref_path.is_file():
        raise FileNotFoundError(f"missing reference {ref_path}")
    if not model_path.is_file():
        raise FileNotFoundError(f"missing model {model_path}")

    import torch

    if str(repo_path) not in sys.path:
        sys.path.insert(0, str(repo_path))
    if str(repo_path / "dacon") not in sys.path:
        sys.path.insert(0, str(repo_path / "dacon"))
    os.chdir(str(repo_path))

    import dacon.inference as dacon_inference

    orig_img = Image.open(in_path).convert("RGBA")
    orig_w, orig_h = orig_img.size
    orig_alpha = orig_img.getchannel("A")
    ref_img = Image.open(ref_path).convert("RGBA")
    ref_line = extract_line_from_ref(ref_img)

    with tempfile.TemporaryDirectory(prefix="vpaint-dacon-") as tmp:
        tmp_dir = Path(tmp)
        char_dir = tmp_dir / "char"
        (char_dir / "line").mkdir(parents=True)
        (char_dir / "ref" / "gt").mkdir(parents=True)
        (char_dir / "ref" / "line").mkdir(parents=True)

        orig_img.save(char_dir / "line" / "0.png")
        ref_img.save(char_dir / "ref" / "gt" / "a.png")
        ref_line.save(char_dir / "ref" / "line" / "a.png")

        class Args:
            config = str(repo_path / "configs" / "inference.yaml")
            model = str(model_path)
            data = str(tmp_dir)
            version = "1_1"

        arg_obj = Args()
        dacon_inference.args = arg_obj
        with torch.inference_mode():
            dacon_inference.main(arg_obj)

        pred_path = char_dir / "pred" / "0.png"
        if not pred_path.is_file():
            raise RuntimeError("inference produced no output")

        pred_img = Image.open(pred_path).convert("RGBA")
        if pred_img.size != (orig_w, orig_h):
            pred_img = pred_img.resize((orig_w, orig_h), Image.Resampling.BILINEAR)
        pred_img.putalpha(orig_alpha)

        out_tmp = out_path.with_suffix(".tmp.png")
        pred_img.save(out_tmp)
        shutil.move(str(out_tmp), str(out_path))

    return {"ok": True, "elapsed_ms": int((time.perf_counter() - t0) * 1000)}


def main() -> int:
    parser = argparse.ArgumentParser(description="DACoN reference colorize sidecar")
    parser.add_argument("--input", help="Target line-art PNG")
    parser.add_argument("--reference", help="Reference colored PNG")
    parser.add_argument("--output", help="Output colorized PNG")
    parser.add_argument("--model", required=True, help="Path to dacon_v1_1.pth")
    parser.add_argument("--serve", action="store_true", help="Persistent JSON-lines mode")
    parser.add_argument(
        "--threads",
        type=int,
        default=int(os.environ.get("VP_DACON_THREADS", min(8, os.cpu_count() or 4))),
        help="PyTorch CPU intra-op threads",
    )
    parser.add_argument(
        "--dacon-repo",
        default=os.environ.get(
            "DACON_REPO", str(Path(__file__).resolve().parent / "dacon_repo")
        ),
        help="Path to cloned kzmngt/DACoN repository",
    )
    args = parser.parse_args()

    import torch

    if args.threads > 0:
        torch.set_num_threads(args.threads)

    repo_path = Path(args.dacon_repo)
    model_path = Path(args.model)
    if not (repo_path / "dacon" / "inference.py").is_file():
        print(f"dacon-sidecar: missing DACoN repo at {repo_path}", file=sys.stderr)
        return 3

    if args.serve:
        print(json.dumps({"ready": True}), flush=True)
        for line in sys.stdin:
            line = line.strip()
            if not line:
                continue
            try:
                req = json.loads(line)
                res = run_once(
                    Path(req["input"]),
                    Path(req["reference"]),
                    Path(req["output"]),
                    model_path,
                    repo_path,
                )
                print(json.dumps(res), flush=True)
            except Exception as exc:
                print(json.dumps({"ok": False, "error": str(exc)}), flush=True)
        return 0

    if not args.input or not args.reference or not args.output:
        print("dacon-sidecar: --input, --reference, and --output are required", file=sys.stderr)
        return 2

    try:
        res = run_once(
            Path(args.input),
            Path(args.reference),
            Path(args.output),
            model_path,
            repo_path,
        )
        print(f"dacon-sidecar: device=cpu gpu_used=false elapsed_ms={res['elapsed_ms']}", file=sys.stderr)
        return 0
    except Exception as exc:
        print(f"dacon-sidecar: {exc}", file=sys.stderr)
        return 3


if __name__ == "__main__":
    raise SystemExit(main())

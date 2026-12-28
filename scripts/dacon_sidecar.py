#!/usr/bin/env python3
"""Standalone DACoN reference-based anime paint bucket colorization sidecar."""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from PIL import Image


def extract_line_from_ref(ref_img: Image.Image) -> Image.Image:
    """Create a binary-like RGBA line image from a colored reference image."""
    gray = ref_img.convert("L")
    # Dark pixels (< 80) are treated as line art; everything else is white.
    line = gray.point(lambda p: 0 if p < 80 else 255).convert("RGBA")
    return line


def main() -> int:
    parser = argparse.ArgumentParser(description="DACoN reference colorize sidecar")
    parser.add_argument("--input", required=True, help="Target line-art PNG")
    parser.add_argument("--reference", required=True, help="Reference colored PNG")
    parser.add_argument("--output", required=True, help="Output colorized PNG")
    parser.add_argument("--model", required=True, help="Path to dacon_v1_1.pth")
    parser.add_argument(
        "--dacon-repo",
        default=os.environ.get(
            "DACON_REPO", str(Path(__file__).resolve().parent / "dacon_repo")
        ),
        help="Path to cloned kzmngt/DACoN repository",
    )
    args = parser.parse_args()

    in_path = Path(args.input)
    ref_path = Path(args.reference)
    out_path = Path(args.output)
    model_path = Path(args.model)
    repo_path = Path(args.dacon_repo)

    if not in_path.is_file():
        print(f"dacon-sidecar: missing input {in_path}", file=sys.stderr)
        return 2
    if not ref_path.is_file():
        print(f"dacon-sidecar: missing reference {ref_path}", file=sys.stderr)
        return 2
    if not model_path.is_file():
        print(f"dacon-sidecar: missing model {model_path}", file=sys.stderr)
        return 3
    if not (repo_path / "dacon" / "inference.py").is_file():
        print(f"dacon-sidecar: missing DACoN repo at {repo_path}", file=sys.stderr)
        return 3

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

        env = os.environ.copy()
        env["PYTHONPATH"] = (
            f"{repo_path}:{env['PYTHONPATH']}"
            if env.get("PYTHONPATH")
            else str(repo_path)
        )
        cmd = [
            sys.executable,
            str(repo_path / "dacon" / "inference.py"),
            "--config",
            str(repo_path / "configs" / "inference.yaml"),
            "--model",
            str(model_path),
            "--data",
            str(tmp_dir),
            "--version",
            "1_1",
        ]
        proc = subprocess.run(cmd, cwd=str(repo_path), env=env, capture_output=True, text=True)
        if proc.returncode != 0:
            print(proc.stderr or proc.stdout, file=sys.stderr)
            return proc.returncode

        pred_path = char_dir / "pred" / "0.png"
        if not pred_path.is_file():
            print("dacon-sidecar: inference produced no output", file=sys.stderr)
            return 3

        pred_img = Image.open(pred_path).convert("RGBA")
        if pred_img.size != (orig_w, orig_h):
            pred_img = pred_img.resize((orig_w, orig_h), Image.Resampling.BILINEAR)
        pred_img.putalpha(orig_alpha)

        out_tmp = out_path.with_suffix(".tmp.png")
        pred_img.save(out_tmp)
        shutil.move(str(out_tmp), str(out_path))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

#!/usr/bin/env python3
"""Export DACoN v1.1 backbones (DINOv2 ViT-L/14 + dino_mlp + UNet) to a single ONNX file.

The exported `dacon_backbone.onnx` can be placed right next to `dacon_v1_1.pth`
so `scripts/dacon_sidecar.py` automatically runs it through ONNX Runtime
(CUDA, ROCm, DirectML on Windows, or CPU) without needing a full PyTorch GPU install.

Usage:
  python3 packaging/ai/export-dacon-onnx.py \
      --model ~/.local/share/vpaint/ai/models/dacon-v1.1/1.1/dacon_v1_1.pth \
      --dacon-repo /path/to/dacon_repo \
      --output ~/.local/share/vpaint/ai/models/dacon-v1.1/1.1/dacon_backbone.onnx
"""
from __future__ import annotations

import argparse
import os
import sys
from pathlib import Path

import torch
import torch.nn as nn


class DaconBackboneExport(nn.Module):
    """Exports DINOv2 + dino_mlp projection + UNet in one batched ONNX graph.

    Inputs:
      dino_in: [B, 3, 518, 518] float32
      unet_in: [B, 3, 512, 512] float32
    Outputs:
      dino_feats: [B, 128, 37, 37] float32 (already projected through dino_mlp!)
      unet_feats: [B, 128, 512, 512] float32
    """

    def __init__(self, dacon_model: nn.Module) -> None:
        super().__init__()
        self.dino = dacon_model.dino
        self.dino_mlp = dacon_model.dino_mlp
        self.unet = dacon_model.unet
        self.dino_dim = int(dacon_model.dino_dim)
        self.feats_dim = int(dacon_model.feats_dim)
        self.feat_h = int(dacon_model.dino_input_size[0]) // 14
        self.feat_w = int(dacon_model.dino_input_size[1]) // 14

    def forward(self, dino_in: torch.Tensor, unet_in: torch.Tensor):
        b = dino_in.shape[0]
        tokens = self.dino.get_intermediate_layers(
            dino_in, n=1, return_class_token=False
        )[0]  # [B, H*W, 1024]
        # Project through dino_mlp at 37x37 resolution (1369 tokens) instead of
        # upscaling 1024 channels to 512x512 — 8x smaller output & bandwidth!
        projected = self.dino_mlp(tokens)  # [B, H*W, 128]
        dino_feats = projected.permute(0, 2, 1).reshape(
            b, self.feats_dim, self.feat_h, self.feat_w
        )
        unet_feats = self.unet(unet_in)
        return dino_feats, unet_feats


def main() -> int:
    parser = argparse.ArgumentParser(description="Export DACoN backbone to ONNX")
    parser.add_argument("--model", required=True, help="Path to dacon_v1_1.pth")
    parser.add_argument("--dacon-repo", required=True, help="Path to kzmngt/DACoN repo")
    parser.add_argument("--output", required=True, help="Output .onnx path")
    parser.add_argument("--opset", type=int, default=17, help="ONNX opset version")
    args = parser.parse_args()

    repo_path = Path(args.dacon_repo).resolve()
    model_path = Path(args.model).resolve()
    out_path = Path(args.output).resolve()

    sys.path.insert(0, str(repo_path))
    sys.path.insert(0, str(repo_path / "dacon"))
    os.chdir(str(repo_path))

    from models import DACoNModel  # type: ignore
    from utils import load_config  # type: ignore

    cfg = load_config(str(repo_path / "configs" / "inference.yaml"))
    model = DACoNModel(cfg["network"], "1_1")
    state = torch.load(str(model_path), map_location="cpu", weights_only=False)
    model.load_state_dict(state, strict=False)
    model.eval()

    wrapper = DaconBackboneExport(model).eval()
    dino_dummy = torch.zeros((1, 3, 518, 518), dtype=torch.float32)
    unet_dummy = torch.zeros((1, 3, 512, 512), dtype=torch.float32)

    out_path.parent.mkdir(parents=True, exist_ok=True)
    print(f"[export-dacon-onnx] Exporting to {out_path} (opset {args.opset})...")
    with torch.inference_mode():
        torch.onnx.export(
            wrapper,
            (dino_dummy, unet_dummy),
            str(out_path),
            opset_version=args.opset,
            input_names=["dino_in", "unet_in"],
            output_names=["dino_feats", "unet_feats"],
            dynamic_axes={
                "dino_in": {0: "batch"},
                "unet_in": {0: "batch"},
                "dino_feats": {0: "batch"},
                "unet_feats": {0: "batch"},
            },
        )
    print(f"[export-dacon-onnx] Done: {out_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

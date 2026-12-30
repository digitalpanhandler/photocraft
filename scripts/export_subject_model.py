"""Convert the author's BiRefNet lite weights to the ONNX file PhotoCraft loads.

Model and code: https://huggingface.co/ZhengPeng7/BiRefNet_lite (MIT, Copyright (c) 2024
ZhengPeng), pinned to REVISION. Loading it runs the author's Python code from that revision.

usage: export_subject_model.py OUTPUT.onnx
"""
import sys

import torch
from torch.onnx import register_custom_op_symbolic
from torch.onnx.symbolic_helper import parse_args
from transformers import AutoModelForImageSegmentation

REPO = "ZhengPeng7/BiRefNet_lite"
REVISION = "aa62cd87eafb9cc43056d08ef3615a14628b831d"
SIZE = 1024


@parse_args("v", "v", "v", "v", "v", "i", "i", "i", "i", "i", "i", "i", "i", "b")
def deform_conv2d(g, x, weight, offset, mask, bias, stride_h, stride_w, pad_h, pad_w,
                  dil_h, dil_w, groups, offset_groups, use_mask):
    # ONNX orders the inputs X, W, offset, bias, mask.
    inputs = [x, weight, offset, bias] + ([mask] if use_mask else [])
    return g.op("DeformConv", *inputs, strides_i=[stride_h, stride_w],
                pads_i=[pad_h, pad_w, pad_h, pad_w], dilations_i=[dil_h, dil_w],
                group_i=groups, offset_group_i=offset_groups)


class Mask(torch.nn.Module):
    def __init__(self, model):
        super().__init__()
        self.model = model

    def forward(self, x):
        # The last output is the finest map, as logits.
        return self.model(x)[-1].sigmoid()


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    model = AutoModelForImageSegmentation.from_pretrained(
        REPO, revision=REVISION, trust_remote_code=True).float().eval()
    register_custom_op_symbolic("torchvision::deform_conv2d", deform_conv2d, 19)
    with torch.no_grad():
        torch.onnx.export(Mask(model), torch.zeros(1, 3, SIZE, SIZE), sys.argv[1],
                          input_names=["input_image"], output_names=["output_image"],
                          opset_version=19, dynamo=False)


if __name__ == "__main__":
    main()

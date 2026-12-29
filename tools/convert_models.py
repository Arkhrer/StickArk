#!/usr/bin/env python3
"""Makes the ONNX models that StickArk downloads from its own page.

The other models come ready from their authors; these three do not. You only need
this to check or to repeat the conversion:

    pip install torch spandrel transformers onnx onnxruntime
    python tools/convert_models.py [folder]

It downloads the original weights (about 540 MB), converts them, and compares the
answers of the two versions. A new conversion works the same, but the bytes may
change with the version of PyTorch, and so would the SHA-256 in src/models.rs.
"""

import hashlib
import importlib.util
import sys
import urllib.request
from pathlib import Path

import numpy as np
import onnxruntime
import torch

S3OD_CODE = (
    "https://raw.githubusercontent.com/KupynOrest/s3od/"
    "11385423e8d04d78b19e71cb166971b79c49f4fe/s3od/s3od/"
)

# where each file comes from, and its SHA-256
SOURCES = {
    "scunet_color_real_psnr.pth": (
        "https://github.com/cszn/KAIR/releases/download/v1.0/scunet_color_real_psnr.pth",
        "fa78899ba2caec9d235a900e91d96c689da71c42029230c2028b00f09f809c2e",
    ),
    "realesr-general-x4v3.pth": (
        "https://github.com/xinntao/Real-ESRGAN/releases/download/v0.2.5.0/realesr-general-x4v3.pth",
        "8dc7edb9ac80ccdc30c3a5dca6616509367f05fbc184ad95b731f05bece96292",
    ),
    "s3od.pt": (
        "https://huggingface.co/okupyn/s3od/resolve/4e4a6c2a97859b318a60bf3d707c03a7d07242a1/s3od.pt",
        "4501d915a37a5fbd06fd745e0185459e811fd02b0fd3b5afe78913e8ccfecb8c",
    ),
    "s3od_code/model.py": (S3OD_CODE + "model.py", "9fb241b3c398ad18e804d718cd7311da06305f849034e43fb6ca2cc68a4f6bfd"),
    "s3od_code/dinov3_config/config.json": (S3OD_CODE + "dinov3_config/config.json", "256b03d594c0ea8287c1afde887f40c8c1c07a849133828085b76a161ff08161"),
    "s3od_code/dinov3_config/preprocessor_config.json": (
        S3OD_CODE + "dinov3_config/preprocessor_config.json",
        "6189e0f54634dadffd973dc3c125ca6a487a9e2bcd99df612c2195af663bb7e9",
    ),
}


def source(folder: Path, name: str) -> Path:
    """Downloads an original file, unless it is already there, and checks it."""
    url, expected = SOURCES[name]
    file = folder / name
    if not file.exists():
        print("downloading", url)
        file.parent.mkdir(parents=True, exist_ok=True)
        urllib.request.urlretrieve(url, file)
    if hashlib.sha256(file.read_bytes()).hexdigest() != expected:
        sys.exit(f"{file} is not the expected file; delete it and try again")
    return file


class SimplePReLU(torch.nn.Module):
    """The same as PReLU, which WebGPU does not have: it would run without the
    graphics card."""

    def __init__(self, original: torch.nn.PReLU):
        super().__init__()
        self.weight = torch.nn.Parameter(original.weight.data.view(1, -1, 1, 1))

    def forward(self, x):
        return torch.relu(x) - self.weight * torch.relu(-x)


def replace_prelu(network: torch.nn.Module):
    for name, child in network.named_children():
        if isinstance(child, torch.nn.PReLU):
            setattr(network, name, SimplePReLU(child))
        else:
            replace_prelu(child)


class BestMask(torch.nn.Module):
    """S3OD suggests three masks and gives a grade to each; this keeps the best."""

    def __init__(self, network: torch.nn.Module):
        super().__init__()
        self.network = network

    def forward(self, x):
        answer = self.network(x)
        best = answer["pred_iou"].argmax(1)[:, None, None, None].expand(-1, 1, 1024, 1024)
        return answer["pred_masks"].gather(1, best).sigmoid()


def convert_restorer(folder: Path, weights: str, output: str):
    """Real-ESRGAN and SCUNet: they take images of any size."""
    import spandrel

    file = source(folder, weights)
    network = spandrel.ModelLoader(device="cpu").load_from_file(str(file)).eval().model
    replace_prelu(network)
    export(
        network,
        torch.rand(1, 3, 256, 192),
        folder / output,
        input_names=["x"],
        output_names=["y"],
        opset_version=17,
        dynamic_axes={"x": {2: "alt", 3: "larg"}, "y": {2: "alt4", 3: "larg4"}},
    )
    compare(network, folder / output, torch.rand(1, 3, 128, 320))


def convert_s3od(folder: Path):
    """S3OD: takes a square of 1024 pixels and returns one mask."""
    weights = source(folder, "s3od.pt")
    code = source(folder, "s3od_code/model.py")
    source(folder, "s3od_code/dinov3_config/config.json")
    source(folder, "s3od_code/dinov3_config/preprocessor_config.json")
    spec = importlib.util.spec_from_file_location("s3od_model", code)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)

    network = module.DPTSegmentation(num_classes=1)
    state = torch.load(weights, map_location="cpu", weights_only=True)
    state = state.get("state_dict", state)
    if "encoder.layer.0.norm1.weight" not in network.state_dict():
        # newer versions of transformers gave these layers another name
        state = {
            name.replace("encoder.layer.", "encoder.model.layer."): value
            for name, value in state.items()
        }
    network.load_state_dict(state)
    network = BestMask(network).eval()
    image = torch.randn(1, 3, 1024, 1024)
    output = folder / "s3od.onnx"
    # ONNX has no antialiasing, which makes no difference when enlarging; the
    # comparison below is with the network as its authors wrote it
    resize = torch.nn.functional.interpolate
    torch.nn.functional.interpolate = lambda *args, antialias=False, **rest: resize(*args, **rest)
    export(network, image, output, input_names=["input"], output_names=["alpha"], opset_version=18)
    torch.nn.functional.interpolate = resize
    compare(network, output, image)


def export(network, example, output: Path, **options):
    torch.onnx.export(network, (example,), str(output), dynamo=False, **options)


def compare(network, converted: Path, image):
    session = onnxruntime.InferenceSession(str(converted), providers=["CPUExecutionProvider"])
    answer = session.run(None, {session.get_inputs()[0].name: image.numpy()})[0]
    difference = np.abs(answer - network(image).numpy()).max()
    print(f"{converted.name}: largest difference {difference:.6f}")
    print("  sha256", hashlib.sha256(converted.read_bytes()).hexdigest())
    if difference > 0.01:
        sys.exit("the converted model does not answer like the original")


def main():
    folder = Path(sys.argv[1] if len(sys.argv) > 1 else "converted-models")
    folder.mkdir(parents=True, exist_ok=True)
    torch.set_grad_enabled(False)
    torch.manual_seed(0)
    convert_restorer(folder, "scunet_color_real_psnr.pth", "scunet-color-real-psnr.onnx")
    convert_restorer(folder, "realesr-general-x4v3.pth", "realesr-general-x4v3.onnx")
    convert_s3od(folder)


if __name__ == "__main__":
    main()

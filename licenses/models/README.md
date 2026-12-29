# AI models

StickArk downloads these models the first time each one is needed. None of them
is part of the program, and each one keeps the license of its authors.

| Model | Used for | Authors | License | Comes from |
|---|---|---|---|---|
| BEN3 | background | [Prama LLC](https://huggingface.co/PramaLLC/BEN3) | MIT, and DINOv3 | [rembg](https://github.com/danielgatis/rembg) |
| BiRefNet-V2 DIS5K | background | [Peng Zheng et al.](https://huggingface.co/ZhengPeng7/BiRefNet-V2-DIS5K) | MIT, and DINOv3 | the authors |
| S3OD | background | [Orest Kupyn et al.](https://github.com/KupynOrest/s3od) | [MIT](S3OD.txt), and [DINOv3](DINOv3.md) | this project |
| SCUNet, `color_real_psnr` | noise | [Kai Zhang et al.](https://github.com/cszn/SCUNet) | [Apache 2.0](SCUNet.txt) | this project |
| Real-ESRGAN, `general-x4v3` | enlarging | [Xintao Wang et al.](https://github.com/xinntao/Real-ESRGAN) | [BSD 3-Clause](Real-ESRGAN.txt) | this project |

BEN3, BiRefNet-V2 and S3OD are built with DINOv3, by Meta. Whoever uses or
redistributes them also accepts [its license](DINOv3.md), which forbids some
uses, such as military ones.

## What was changed

The three models that come from this project were converted from PyTorch to ONNX,
without any training, by [tools/convert_models.py](../../tools/convert_models.py):

- **S3OD** suggests three masks and a grade for each. The converted version
  returns only the best one.
- **Real-ESRGAN**: the PReLU layers were written as two ReLU, with the same
  result, to run on the graphics card.
- **SCUNet**: only the format changed.

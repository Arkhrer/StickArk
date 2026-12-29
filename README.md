<h1><img src="assets/icon.svg" width="40" alt=""> StickArk</h1>

Turns images and GIFs into stickers for WhatsApp and Discord. An AI model removes
the background, on your own computer, and StickArk draws the line, the white
outline and the shadow.

![A picture of Oguri Cap with a red scribble behind her and, beside it, the sticker, without the scribble](docs/example.webp)

- **Still and animated**, even together in the same pack.
- **Your images stay with you.** The internet is only used to download the models.
- **Any graphics card**, through Vulkan or Direct3D 12, and also without one.
- **By window or by command line**, in English and in Portuguese.

![The window of StickArk, with three stickers](docs/window.webp)

## Install

Download the package from the [latest release](https://github.com/Arkhrer/StickArk/releases/latest)
and extract it.

- **Linux** (glibc 2.39 or newer, like Ubuntu 24.04, and fontconfig): run
  `./install.sh` to have StickArk in the menu, or just `./stickark`.
  `./install.sh --remove` takes it out.
- **Windows** 10 or 11, 64 bits: open `stickark.exe`. The program is not signed,
  so Windows may ask for a confirmation the first time. This version is newer and
  less tested than the one for Linux.

The first sticker takes longer, because it downloads the model that finds the
subject (434 MB). The others are only downloaded if you choose them.

## Use

Add images, or paste one with Ctrl+V. For each sticker you can choose:

- **The model.** BEN3 is a good start. If it leaves something behind, try S3OD,
  or BiRefNet, the most precise. The three can also vote.
- **The style**: the width and the color of the line, the outline (plain, paper,
  torn paper, vinyl or holographic) and the shadow.
- **The part of the animation**, in a timeline that also finds the best loop.
- **Corrections by hand**, with a brush that follows the edges.

A project (`.stickark`) keeps everything, to continue another day.

### To WhatsApp

*Create the pack* saves a `.wastickers` file with 3 to 30 stickers. WhatsApp does
not open it by itself: send it to your phone and import it with an app such as
[Stickers](https://github.com/lolocomotive/stickers), for Android.

### To Discord

*File > Save all for Discord* makes PNG files with the size that Discord wants, ready
to upload in the settings of a server. Animations are limited to 5 seconds.

### In the terminal

```sh
stickark photo.png sticker.webp
stickark a.png b.gif c.png pack.wastickers --title "My stickers" --author Ark
stickark a.png b.gif folder --discord
stickark --help
```

## Graphics card

| Model | Memory of the card |
|---|---|
| BEN3, S3OD, noise reduction | 2.5 GB |
| BiRefNet | 4 GB |

A model that does not fit runs on the processor, which takes some seconds more
for each image, or for each frame of an animation.

## Build

With a recent stable [Rust](https://rustup.rs) and, on Linux, the development
files of fontconfig (`libfontconfig1-dev` on Ubuntu):

```sh
cargo run --release
cargo test
tools/package.sh   # the same packages of the releases, in target/package
```

## Licenses

StickArk is free software, under the [MIT license](LICENSE). It is not made by
WhatsApp or Discord, nor connected to them.

The models have licenses of their own, [listed here](licenses/models/README.md).
The three that find the subject are **Built with DINOv3**, whose
[license](licenses/models/DINOv3.md) forbids some uses, such as military ones.

The interface is made with [Slint](https://slint.dev), and the models run on
[ONNX Runtime](https://onnxruntime.ai), through [ort](https://ort.pyke.io).

The character in the pictures above is Oguri Cap, from *Uma Musume: Cinderella
Gray*. She belongs to her owners, is here only as an example, and is not covered
by the license of StickArk.

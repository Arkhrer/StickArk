# Licenses

StickArk itself uses the [MIT license](../LICENSE). What comes with it, or is
downloaded by it, keeps its own:

- [models](models/README.md): the AI models, downloaded when they are needed.
- `libraries`: what is inside the program or beside it.
  - ONNX Runtime, which runs the models, and the libraries inside it.
  - Dawn, which talks to the graphics card, and on Windows DirectX Shader
    Compiler.
  - Taffy, whose package does not bring its license.
  - `rust.txt`, only in the packages: all the libraries written in Rust.
    [tools/library_licenses.py](../tools/library_licenses.py) writes it.

use slint_build::{CompilerConfiguration, DefaultTranslationContext};

fn main() {
    let config = CompilerConfiguration::new()
        .with_style("fluent".to_string()) // the same look on every system
        .with_edition((1, 19))
        .with_bundled_translations("lang")
        .with_default_translation_context(DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/main.slint", config).expect("the interface has an error");

    // look for libwebgpu_dawn.so beside the program, wherever it is installed
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
    }

    // what Windows shows in its folders: the icon, the name and the version
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("assets/icon.ico")
        .set("ProductName", "StickArk")
        .set("FileDescription", "StickArk") // the name in the Task Manager
        .compile()
        .expect("the icon could not be added to the program");
}

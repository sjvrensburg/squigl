fn main() {
    // ONNX Runtime's WebGPU provider is a separate library `ort` copies next to the
    // binary (`libwebgpu_dawn.so`, `.dylib`); look there first.
    // Windows finds a DLL next to the exe anyway.
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        // Beside the binary (a build, the release archive), or where the deb and rpm
        // put it: /usr/bin/squigl and /usr/lib/squigl/.
        Ok("linux") => {
            println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
            println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN/../lib/squigl");
        }
        Ok("macos") => {
            println!("cargo:rustc-link-arg-bins=-Wl,-rpath,@executable_path");
            println!("cargo:rustc-link-arg-bins=-Wl,-rpath,@executable_path/../Frameworks");
        }
        _ => {}
    }
    tauri_build::build()
}

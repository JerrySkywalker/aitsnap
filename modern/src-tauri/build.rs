// SPDX-License-Identifier: Apache-2.0
fn main() {
    if std::env::var_os("CARGO_CFG_TARGET_OS").is_some_and(|os| os == "windows") {
        println!("cargo:rerun-if-changed=native/word_dispatch.cpp");
        cc::Build::new()
            .cpp(true)
            .std("c++17")
            .flag_if_supported("/EHsc")
            .file("native/word_dispatch.cpp")
            .compile("aitsnap_word_dispatch");
        for lib in ["ole32", "oleaut32", "uuid"] {
            println!("cargo:rustc-link-lib={lib}");
        }
    }
    tauri_build::build();
}

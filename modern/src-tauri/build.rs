// SPDX-License-Identifier: Apache-2.0
fn main() {
    if std::env::var_os("CARGO_CFG_TARGET_OS").is_some_and(|os| os == "windows") {
        for source in [
            "native/word_dispatch.cpp",
            "native/word_process.cpp",
            "native/word_process.h",
        ] {
            println!("cargo:rerun-if-changed={source}");
        }
        cc::Build::new()
            .cpp(true)
            .std("c++17")
            .flag_if_supported("/EHsc")
            .files(["native/word_dispatch.cpp", "native/word_process.cpp"])
            .compile("aitsnap_word_dispatch");
        for lib in [
            "ole32", "oleaut32", "oleacc", "advapi32", "wintrust", "crypt32", "user32", "uuid",
        ] {
            println!("cargo:rustc-link-lib={lib}");
        }
    }
    tauri_build::build();
}

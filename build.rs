use std::{env, fs, path::PathBuf};

fn spelling_table() {
    let mut entries: Vec<_> = typos_dict::WORD
        .map
        .entries()
        .map(|(key, words)| (key.convert().to_folded_case(), words.join(", ")))
        .collect();
    entries.sort_unstable();
    let mut offsets = Vec::with_capacity(4 * (entries.len() + 1));
    let mut text = String::new();
    for (key, value) in entries {
        assert!(!key.contains('\t'));
        offsets.extend_from_slice(&u32::try_from(text.len()).unwrap().to_le_bytes());
        text.push_str(&key);
        text.push('\t');
        text.push_str(&value);
    }
    offsets.extend_from_slice(&u32::try_from(text.len()).unwrap().to_le_bytes());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("spelling.idx"), offsets).unwrap();
    fs::write(out.join("spelling.txt"), text).unwrap();
}

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        panic!("Ye currently supports Windows targets only.");
    }
    println!("cargo:rerun-if-changed=build.rs");
    spelling_table();
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        if cfg!(debug_assertions) {
            println!("cargo:rustc-link-arg-bin=ye=/STACK:8388608");
        }
        println!("cargo:rustc-link-arg-bin=ye=delayimp.lib");
        for name in [
            "api-ms-win-core-winrt-l1-1-0",
            "advapi32",
            "crypt32",
            "psapi",
            "shell32",
            "user32",
            "ole32",
            "oleaut32",
            "gdi32",
            "combase",
            "pdh",
            "powrprof",
            "iphlpapi",
            "secur32",
            "userenv",
            "ws2_32",
        ] {
            println!("cargo:rustc-link-arg-bin=ye=/DELAYLOAD:{name}.dll");
        }
    }
}

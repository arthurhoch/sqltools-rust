use std::env;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && env::var("PROFILE").as_deref() == Ok("release")
    {
        println!("cargo::rustc-link-arg-bin=sqltools-rust=-Wl,-x");
    }
}

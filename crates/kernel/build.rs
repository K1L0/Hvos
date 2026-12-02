fn main() {
    if std::env::var("TARGET").as_deref() == Ok("x86_64-unknown-none") {

        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo:rustc-link-arg=-T{dir}/linker.ld");
        println!("cargo:rustc-link-arg=--no-dynamic-linker");
        println!("cargo:rerun-if-changed=linker.ld");
    }
}

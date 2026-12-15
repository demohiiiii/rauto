fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if cfg!(feature = "web") {
        println!("cargo:rerun-if-changed=static");
    }
    if cfg!(any(feature = "cli", feature = "server")) {
        println!("cargo:rerun-if-changed=migrations");
        println!("cargo:rerun-if-changed=assets/ntc_templates/templates");
    }
}

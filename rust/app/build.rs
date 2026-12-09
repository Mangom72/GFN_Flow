fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=gfn-flow.rc");
        println!("cargo:rerun-if-changed=../../assets/gfn-flow.ico");
        println!("cargo:rerun-if-changed=../../assets/tray-on-dark.ico");
        println!("cargo:rerun-if-changed=../../assets/tray-on-light.ico");
        embed_resource::compile("gfn-flow.rc", embed_resource::NONE).manifest_optional().expect("icon resource");
    }
}

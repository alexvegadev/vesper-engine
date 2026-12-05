fn main() {
    println!("cargo:rerun-if-changed=res/app.rc");
    println!("cargo:rerun-if-changed=res/app.manifest");

    #[cfg(target_os = "windows")]
    {
        let _ = embed_resource::compile("res/app.rc", embed_resource::NONE);
    }
}

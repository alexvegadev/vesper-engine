#[cfg(target_os = "windows")]
#[path = "src/app_icon.rs"]
mod app_icon;

fn main() {
    println!("cargo:rerun-if-changed=res/app.rc");
    println!("cargo:rerun-if-changed=res/app.manifest");
    println!("cargo:rerun-if-changed=src/app_icon.rs");

    #[cfg(target_os = "windows")]
    {
        use std::path::PathBuf;

        let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR not set"));
        let ico_path = out_dir.join("vesper.ico");
        let manifest_dst = out_dir.join("app.manifest");
        let rc_path = out_dir.join("app.rc");

        let ico_bytes = app_icon::encode_vesper_ico(&[16, 32, 48, 64, 128, 256]);
        std::fs::write(&ico_path, ico_bytes).expect("failed to write generated vesper.ico");
        std::fs::copy("res/app.manifest", &manifest_dst)
            .expect("failed to copy res/app.manifest to OUT_DIR");
        std::fs::write(
            &rc_path,
            "1 24 \"app.manifest\"\r\n1 ICON \"vesper.ico\"\r\n",
        )
        .expect("failed to write generated app.rc");

        let _ = embed_resource::compile(&rc_path, embed_resource::NONE);
    }
}

#[cfg(target_os = "windows")]
#[path = "../vesper-host/src/icon.rs"]
mod app_icon;

fn main() {
    println!("cargo:rerun-if-changed=res/app.manifest");
    println!("cargo:rerun-if-changed=../vesper-host/src/icon.rs");

    #[cfg(target_os = "windows")]
    {
        use std::path::PathBuf;

        let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR not set"));
        let ico_path = out_dir.join("vesper.ico");
        let manifest_dst = out_dir.join("app.manifest");
        let rc_path = out_dir.join("app.rc");

        let major = std::env::var("CARGO_PKG_VERSION_MAJOR").unwrap_or_else(|_| "0".into());
        let minor = std::env::var("CARGO_PKG_VERSION_MINOR").unwrap_or_else(|_| "1".into());
        let patch = std::env::var("CARGO_PKG_VERSION_PATCH").unwrap_or_else(|_| "0".into());
        let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".into());

        let ico_bytes = app_icon::encode_vesper_ico(&[16, 32, 48, 64, 128, 256]);
        std::fs::write(&ico_path, ico_bytes).expect("failed to write generated vesper.ico");
        std::fs::copy("res/app.manifest", &manifest_dst)
            .expect("failed to copy res/app.manifest to OUT_DIR");

        let rc_content = format!(
            "1 24 \"app.manifest\"\r\n\
             1 ICON \"vesper.ico\"\r\n\
             1 VERSIONINFO\r\n\
             FILEVERSION {major},{minor},{patch},0\r\n\
             PRODUCTVERSION {major},{minor},{patch},0\r\n\
             FILEFLAGSMASK 0x3fL\r\n\
             FILEFLAGS 0x0L\r\n\
             FILEOS 0x40004L\r\n\
             FILETYPE 0x1L\r\n\
             FILESUBTYPE 0x0L\r\n\
             BEGIN\r\n\
                 BLOCK \"StringFileInfo\"\r\n\
                 BEGIN\r\n\
                     BLOCK \"040904b0\"\r\n\
                     BEGIN\r\n\
                         VALUE \"CompanyName\", \"Vesper Engine Contributors\"\r\n\
                         VALUE \"FileDescription\", \"Vesper Engine Control Center\"\r\n\
                         VALUE \"FileVersion\", \"{version}\"\r\n\
                         VALUE \"InternalName\", \"vesper-ui\"\r\n\
                         VALUE \"OriginalFilename\", \"vesper-ui.exe\"\r\n\
                         VALUE \"ProductName\", \"Vesper Engine\"\r\n\
                         VALUE \"ProductVersion\", \"{version}\"\r\n\
                     END\r\n\
                 END\r\n\
                 BLOCK \"VarFileInfo\"\r\n\
                 BEGIN\r\n\
                     VALUE \"Translation\", 0x409, 1200\r\n\
                 END\r\n\
             END\r\n"
        );
        std::fs::write(&rc_path, rc_content).expect("failed to write generated app.rc");

        let _ = embed_resource::compile(&rc_path, embed_resource::NONE);
    }
}

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    // SignPath checks the same product name and version on all three Windows binaries.
    let version = env!("CARGO_PKG_VERSION");
    let numeric = format!("{},{},{},0", env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR"), env!("CARGO_PKG_VERSION_PATCH"));
    let rc = Path::new(&std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("ext-host.rc");
    let resource = format!(
        r#"#include <winver.h>
1 VERSIONINFO
FILEVERSION {numeric}
PRODUCTVERSION {numeric}
FILEOS VOS_NT_WINDOWS32
FILETYPE VFT_APP
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "CompanyName", "Heronite"
            VALUE "FileDescription", "Heronite extension host"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "heronite-ext-host"
            VALUE "OriginalFilename", "heronite-ext-host.exe"
            VALUE "ProductName", "Heronite"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#
    );
    std::fs::write(&rc, resource).expect("writing ext-host.rc");
    embed_resource::compile(&rc, embed_resource::NONE).manifest_required().expect("compiling ext-host.rc");
}

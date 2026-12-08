//! Windows GUI 子系统的图标与 manifest 在构建时嵌入，不依赖工作目录。
fn main() {
    println!("cargo:rerun-if-changed=../../assets/icons/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let root = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo sets manifest directory"),
    );
    let output =
        std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo sets output directory"));
    let icon = root
        .join("../../assets/icons/icon.ico")
        .canonicalize()
        .expect("application icon exists");
    let resource = output.join("mystocks.rc");
    let icon_path = icon.to_string_lossy().replace('\\', "/");
    std::fs::write(&resource, format!("1 ICON \"{icon_path}\"\n"))
        .expect("write resource description");
    embed_resource::compile(&resource, embed_resource::NONE)
        .manifest_required()
        .expect("Windows SDK resource compiler is required");
}

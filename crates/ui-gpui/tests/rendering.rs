fn main() -> anyhow::Result<()> {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/verification/rendered");
    mystocks_ui_gpui::render_acceptance(&root)
}

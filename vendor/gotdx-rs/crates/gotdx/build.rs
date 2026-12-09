fn main() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let lock = manifest
        .join("..")
        .join("..")
        .join("parity")
        .join("upstream.lock");
    let commit = std::fs::read_to_string(lock)
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("go_commit = ").map(str::trim))
                .map(|value| value.trim_matches('"').to_string())
        })
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=GOTDX_UPSTREAM_COMMIT={commit}");
    println!("cargo:rerun-if-changed=../../parity/upstream.lock");
}

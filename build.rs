fn main() {
    // Track additions/removals as well as changes to existing embedded files.
    println!("cargo:rerun-if-changed=web/dist");
    assert!(
        std::path::Path::new("web/dist/index.html").is_file(),
        "build the Vue frontend first: npm --prefix web run build (or make build)"
    );
}

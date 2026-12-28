//! eyeron comes from crates.io with its `cli` feature off, so no HTTP client
//! (and no `ring`, which broke the linux-aarch64 wheel) is linked.

use std::process::Command;

// @tg: verifies:: [[openspec:eyeron-dependency#Registry dependency without network clients#No HTTP client]] {since: "2026-12-28", level: integration}
#[test]
fn no_http_client() {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args([
            "tree",
            "-e",
            "normal",
            "-p",
            "tm-n3",
            "--prefix",
            "none",
            "--offline",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo tree runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let tree = String::from_utf8(out.stdout).unwrap();
    assert!(tree.lines().any(|l| l.starts_with("eyeron ")), "{tree}");
    for client in [
        "ureq ",
        "reqwest ",
        "hyper ",
        "isahc ",
        "curl ",
        "attohttpc ",
        "ring ",
    ] {
        assert!(
            !tree.lines().any(|l| l.starts_with(client)),
            "{client}in the normal dependencies of tm-n3:\n{tree}"
        );
    }
}

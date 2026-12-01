use std::path::PathBuf;

/// The text of `tests/fixtures/<area>/<name>`.
#[allow(dead_code)]
pub fn fixture(area: &str, name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(area)
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Decode a fixture into `T`, failing with serde's message.
#[allow(dead_code)]
pub fn decode<T: serde::de::DeserializeOwned>(area: &str, name: &str) -> T {
    serde_json::from_str(&fixture(area, name)).unwrap_or_else(|e| panic!("{area}/{name}: {e}"))
}

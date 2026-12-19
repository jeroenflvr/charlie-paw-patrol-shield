use std::collections::HashMap;

/// `ESPNOW_KEY` must match the shield's, so it comes from the shield's `.env` (or the
/// environment, which takes precedence).
fn main() {
    println!("cargo:rerun-if-changed=../.env");
    println!("cargo:rerun-if-env-changed=ESPNOW_KEY");
    let key = std::env::var("ESPNOW_KEY")
        .ok()
        .or_else(|| read_dotenv("../.env").remove("ESPNOW_KEY"))
        .unwrap_or_default();
    if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        panic!(
            "Set ESPNOW_KEY (64 hex digits) in the shield's .env; the remote needs the same key"
        );
    }
    println!("cargo:rustc-env=ESPNOW_KEY={key}");
    println!("cargo:rustc-link-arg=-Tlinkall.x");
}

fn read_dotenv(path: &str) -> HashMap<String, String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.starts_with('#') {
                return None;
            }
            let line = line.strip_prefix("export ").unwrap_or(line);
            let (key, value) = line.split_once('=')?;
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                .unwrap_or(value);
            Some((key.trim().to_string(), value.to_string()))
        })
        .collect()
}

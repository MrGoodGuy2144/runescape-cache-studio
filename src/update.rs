//! Looks on GitHub for a newer version of this program.
#[cfg(not(target_arch = "wasm32"))]
use anyhow::Context;
use anyhow::Result;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
const LATEST: &str = "https://api.github.com/repos/MrGoodGuy2144/runescape-cache-studio/releases/latest";
/// The project itself.
pub const HOME: &str = "https://github.com/MrGoodGuy2144/runescape-cache-studio";
/// The page where it can be downloaded.
pub const PAGE: &str = "https://github.com/MrGoodGuy2144/runescape-cache-studio/releases/latest";

/// The number of the newest version when it is newer than this one.
#[cfg(not(target_arch = "wasm32"))]
pub fn newer() -> Result<Option<String>> {
    let agent = ureq::get(LATEST).config().timeout_global(Some(Duration::from_secs(20))).build();
    let mut r = agent.header("User-Agent", "runescape-cache-studio").call()?;
    let v: serde_json::Value = serde_json::from_slice(&r.body_mut().with_config().limit(1 << 20).read_to_vec()?)?;
    let tag = v["tag_name"].as_str().context("no version in the answer")?;
    Ok(is_newer(tag, env!("CARGO_PKG_VERSION")).then(|| tag.trim_start_matches('v').to_string()))
}
/// The website is always the newest one.
#[cfg(target_arch = "wasm32")]
pub fn newer() -> Result<Option<String>> {
    Ok(None)
}
#[cfg(not(target_arch = "wasm32"))]
fn is_newer(tag: &str, own: &str) -> bool {
    let parse = |s: &str| s.trim_start_matches('v').split('.').map(|p| p.parse::<u32>().ok()).collect::<Option<Vec<_>>>();
    matches!((parse(tag), parse(own)), (Some(a), Some(b)) if a > b)
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions() {
        let newer = super::is_newer;
        assert!(newer("v1.20.0", "1.19.3") && newer("v2.0.0", "1.99.0") && newer("v1.19.10", "1.19.9"));
        assert!(!newer("v1.19.0", "1.19.0") && !newer("v1.9.0", "1.19.0") && !newer("v1.20.0-beta", "1.19.0") && !newer("", "1.19.0"));
    }

    #[test]
    #[ignore = "asks GitHub"]
    fn asks() {
        super::newer().unwrap();
    }
}

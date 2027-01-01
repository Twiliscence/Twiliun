use std::time::Duration;

use serde::Deserialize;

const MANIFEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub versions: Vec<Version>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Version {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub url: String,
    pub sha1: String,
}

impl Version {
    pub fn is_release(&self) -> bool {
        self.kind == "release"
    }
}

pub async fn fetch_manifest() -> Result<Manifest, reqwest::Error> {
    reqwest::Client::builder()
        .https_only(true)
        .timeout(Duration::from_secs(20))
        .build()?
        .get(MANIFEST_URL)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_manifest() {
        let json = r#"{"latest":{"release":"1.0"},"versions":[
            {"id":"1.0","type":"release","url":"u","sha1":"s","time":"t"},
            {"id":"b1.0","type":"old_beta","url":"u","sha1":"s"}]}"#;
        let manifest: Manifest = serde_json::from_str(json).unwrap();
        let releases: Vec<_> = manifest
            .versions
            .iter()
            .filter(|v| v.is_release())
            .collect();
        assert_eq!(releases.len(), 1);
        assert_eq!(releases[0].id, "1.0");
    }
}

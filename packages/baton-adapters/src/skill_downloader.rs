use async_trait::async_trait;
use baton_core::ports::skill_downloader::{DownloadedSkill, DownloadedSkillFile, SkillDownloader};
use std::time::Duration;

const MAX_ENTRIES: usize = 500;
const MAX_BYTES: usize = 10 * 1024 * 1024;

/// Read a response body without exceeding what is left of the import's size budget.
async fn read_limited(
    mut response: reqwest::Response,
    remaining: &mut usize,
) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        *remaining = remaining
            .checked_sub(chunk.len())
            .ok_or("The skill folder exceeds the 10 MiB import limit.")?;
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub struct GithubSkillDownloader {
    client: reqwest::Client,
}
impl Default for GithubSkillDownloader {
    fn default() -> Self {
        Self {
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(30))
                .build()
                .expect("static HTTP client configuration is valid"),
        }
    }
}

#[async_trait]
impl SkillDownloader for GithubSkillDownloader {
    async fn download_skill(&self, url: &str) -> Result<DownloadedSkill, String> {
        let parsed =
            reqwest::Url::parse(url).map_err(|_| "Enter a valid skill URL.".to_string())?;
        let parts: Vec<_> = parsed
            .path_segments()
            .ok_or("Enter a skill folder URL.")?
            .collect();
        if parsed.host_str() != Some("github.com") {
            return Err(format!(
                "No skill importer is registered for host {:?}.",
                parsed.host_str().unwrap_or_default()
            ));
        }
        if parts.len() < 5 || parts[2] != "tree" {
            return Err("Enter a GitHub repository folder URL containing a skill folder.".into());
        }
        let root = format!(
            "https://api.github.com/repos/{}/{}/contents/{}?ref={}",
            parts[0],
            parts[1],
            parts[4..].join("/"),
            parts[3]
        );
        let mut pending = vec![(root, String::new())];
        let mut files = Vec::new();
        let mut remaining = MAX_BYTES;
        let mut entry_count = 0;
        while let Some((endpoint, prefix)) = pending.pop() {
            let response = self
                .client
                .get(endpoint)
                .header("User-Agent", "baton")
                .send()
                .await
                .map_err(|error| error.to_string())?;
            if !response.status().is_success() {
                return Err("Could not download the skill folder from GitHub.".into());
            }
            let entries: Vec<serde_json::Value> =
                serde_json::from_slice(&read_limited(response, &mut remaining).await?)
                    .map_err(|error| error.to_string())?;
            entry_count += entries.len();
            if entry_count > MAX_ENTRIES {
                return Err(format!(
                    "The skill folder exceeds the {MAX_ENTRIES} entry import limit."
                ));
            }
            for entry in entries {
                let name = entry
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .ok_or("GitHub entry has no name")?;
                let path = if prefix.is_empty() {
                    name.to_owned()
                } else {
                    format!("{prefix}/{name}")
                };
                match entry.get("type").and_then(serde_json::Value::as_str) {
                    Some("dir") => pending.push((
                        entry
                            .get("url")
                            .and_then(serde_json::Value::as_str)
                            .ok_or("GitHub directory has no URL")?
                            .to_owned(),
                        path,
                    )),
                    Some("file") => {
                        let download_url = entry
                            .get("download_url")
                            .and_then(serde_json::Value::as_str)
                            .ok_or("GitHub file has no download URL")?;
                        let response = self
                            .client
                            .get(download_url)
                            .header("User-Agent", "baton")
                            .send()
                            .await
                            .map_err(|error| error.to_string())?
                            .error_for_status()
                            .map_err(|error| error.to_string())?;
                        files.push(DownloadedSkillFile {
                            path,
                            contents: read_limited(response, &mut remaining).await?,
                        });
                    }
                    _ => {}
                }
            }
        }
        let skill_md = files
            .iter()
            .find(|file| file.path == "SKILL.md")
            .ok_or("Could not find SKILL.md in the GitHub folder.")?;
        let skill_md =
            String::from_utf8(skill_md.contents.clone()).map_err(|_| "SKILL.md must be UTF-8.")?;
        Ok(DownloadedSkill { skill_md, files })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn body_size_budget_is_shared_across_responses() {
        let response = |size: usize| reqwest::Response::from(http::Response::new(vec![0u8; size]));
        let mut remaining = 10;
        assert_eq!(
            read_limited(response(6), &mut remaining)
                .await
                .unwrap()
                .len(),
            6
        );
        assert_eq!(remaining, 4);
        assert!(read_limited(response(5), &mut remaining).await.is_err());
    }
}

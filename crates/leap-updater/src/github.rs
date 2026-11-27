//! GitHub Releases API client, SemVer comparison, and multi-version changelog
//! aggregation (GPL-3.0-or-later).

use std::time::Duration;

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::{UpdateError, UpdaterConfig};

/// Default GitHub Releases REST API endpoint for LEAP.
pub const DEFAULT_RELEASES_API_URL: &str =
    "https://api.github.com/repos/shanedertrain/leap/releases?per_page=20";

/// Public GitHub Releases web URL for browser fallback / "View on GitHub".
pub const DEFAULT_RELEASES_PAGE_URL: &str = "https://github.com/shanedertrain/leap/releases";

/// One downloadable asset attached to a GitHub Release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    pub size: u64,
}

/// Normalized metadata for a single published LEAP release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseEntry {
    pub version: String,
    pub tag_name: String,
    pub title: String,
    pub published_at: String,
    pub html_url: String,
    pub body_markdown: String,
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

/// Build a configured `ureq::Agent` with explicit timeouts and `User-Agent`.
pub(crate) fn build_agent(current_version: &str, timeout_secs: u64) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .user_agent(format!("LEAP/{current_version}"))
        .build();
    config.into()
}

/// Fetch all published GitHub releases strictly newer than `config.current_version`,
/// sorted newest-first.
pub fn fetch_newer_releases(config: &UpdaterConfig) -> Result<Vec<ReleaseEntry>, UpdateError> {
    let agent = build_agent(&config.current_version, 20);
    let mut resp = agent
        .get(&config.api_url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| UpdateError::Network(e.to_string()))?;

    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| UpdateError::Network(e.to_string()))?;

    parse_releases_json(&body, &config.current_version, config.include_prereleases)
}

/// Pure parser: given a GitHub Releases JSON array (or single release object),
/// return all non-draft releases with SemVer strictly greater than `current_version`,
/// sorted descending (newest first).
pub fn parse_releases_json(
    json_str: &str,
    current_version: &str,
    include_prereleases: bool,
) -> Result<Vec<ReleaseEntry>, UpdateError> {
    let current = parse_semver(current_version)?;

    let raw_list: Vec<GhRelease> = if json_str.trim_start().starts_with('[') {
        serde_json::from_str(json_str).map_err(|e| UpdateError::Json(e.to_string()))?
    } else {
        let single: GhRelease =
            serde_json::from_str(json_str).map_err(|e| UpdateError::Json(e.to_string()))?;
        vec![single]
    };

    let mut newer: Vec<(Version, ReleaseEntry)> = Vec::new();
    for rel in raw_list {
        if rel.draft {
            continue;
        }
        if rel.prerelease && !include_prereleases {
            continue;
        }
        let Ok(ver) = parse_semver(&rel.tag_name) else {
            continue;
        };
        if !ver.pre.is_empty() && !include_prereleases {
            continue;
        }
        if ver <= current {
            continue;
        }

        let title = rel
            .name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("LEAP {}", rel.tag_name));
        let entry = ReleaseEntry {
            version: ver.to_string(),
            tag_name: rel.tag_name.clone(),
            title,
            published_at: rel.published_at.unwrap_or_default(),
            html_url: rel
                .html_url
                .unwrap_or_else(|| format!("{DEFAULT_RELEASES_PAGE_URL}/tag/{}", rel.tag_name)),
            body_markdown: rel.body.unwrap_or_default(),
            assets: rel
                .assets
                .into_iter()
                .map(|a| ReleaseAsset {
                    name: a.name,
                    browser_download_url: a.browser_download_url,
                    size: a.size,
                })
                .collect(),
        };
        newer.push((ver, entry));
    }

    newer.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(newer.into_iter().map(|(_, entry)| entry).collect())
}

/// Combine release notes across one or more newer releases into a single clean
/// Markdown changelog document (newest first).
pub fn format_aggregated_changelog(releases: &[ReleaseEntry]) -> String {
    if releases.is_empty() {
        return String::new();
    }
    if releases.len() == 1 {
        let r = &releases[0];
        if r.body_markdown.trim().is_empty() {
            return format!("# {}\n\nNo release notes provided.", r.title);
        }
        return r.body_markdown.trim().to_string();
    }

    let mut out = String::new();
    for (idx, r) in releases.iter().enumerate() {
        if idx > 0 {
            out.push_str("\n\n---\n\n");
        }
        let date_suffix = format_date_short(&r.published_at);
        if date_suffix.is_empty() {
            out.push_str(&format!("# {}\n\n", r.title));
        } else {
            out.push_str(&format!("# {} ({})\n\n", r.title, date_suffix));
        }
        let body = r.body_markdown.trim();
        if body.is_empty() {
            out.push_str("No release notes provided.");
        } else {
            // Avoid duplicating a top-level `# Title` if the release body already begins with one.
            let stripped = body
                .strip_prefix("# ")
                .and_then(|rest| rest.split_once('\n').map(|(_, tail)| tail.trim_start()))
                .unwrap_or(body);
            out.push_str(stripped);
        }
    }
    out
}

/// Extract the `YYYY-MM-DD` portion of an ISO-8601 timestamp if present.
pub fn format_date_short(iso: &str) -> &str {
    if iso.len() >= 10 && iso.as_bytes()[4] == b'-' && iso.as_bytes()[7] == b'-' {
        &iso[..10]
    } else {
        iso.trim()
    }
}

/// Parse a SemVer version string, tolerating a leading `v` or `V`.
pub fn parse_semver(raw: &str) -> Result<Version, UpdateError> {
    let cleaned = raw.trim().trim_start_matches(['v', 'V']);
    Version::parse(cleaned)
        .map_err(|e| UpdateError::InvalidVersion(format!("{raw:?}: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_filters_and_aggregates_multi_version_releases() {
        let json = r###"[
            {
                "tag_name": "v1.3.0-rc.1",
                "name": "LEAP v1.3.0-rc.1",
                "draft": false,
                "prerelease": true,
                "published_at": "2026-12-02T12:00:00Z",
                "body": "RC notes",
                "assets": []
            },
            {
                "tag_name": "v1.3.0-draft",
                "name": "Draft",
                "draft": true,
                "prerelease": false,
                "body": "Hidden draft",
                "assets": []
            },
            {
                "tag_name": "v1.1.0",
                "name": "LEAP v1.1.0",
                "draft": false,
                "prerelease": false,
                "published_at": "2026-11-26T10:00:00Z",
                "body": "## Highlights\n- MCP IPC\n- Fullscreen focus",
                "assets": []
            },
            {
                "tag_name": "v1.2.0",
                "name": "LEAP v1.2.0",
                "draft": false,
                "prerelease": false,
                "published_at": "2026-11-27T07:00:00Z",
                "body": "# LEAP v1.2.0\n\n## Highlights\n- 10M-row engine\n- GPU scatter",
                "assets": [
                    {
                        "name": "leap-1.2.0-linux-x86_64.tar.gz",
                        "browser_download_url": "https://example.invalid/linux.tar.gz",
                        "size": 12345
                    }
                ]
            },
            {
                "tag_name": "v1.0.0",
                "name": "LEAP v1.0.0",
                "draft": false,
                "prerelease": false,
                "published_at": "2026-11-25T07:00:00Z",
                "body": "Initial release",
                "assets": []
            }
        ]"###;

        let releases = parse_releases_json(json, "1.0.0", false).unwrap();
        assert_eq!(releases.len(), 2);
        assert_eq!(releases[0].version, "1.2.0");
        assert_eq!(releases[1].version, "1.1.0");

        let md = format_aggregated_changelog(&releases);
        assert!(md.contains("LEAP v1.2.0 (2026-11-27)"));
        assert!(md.contains("10M-row engine"));
        assert!(md.contains("LEAP v1.1.0 (2026-11-26)"));
        assert!(md.contains("MCP IPC"));
        assert!(!md.contains("RC notes"));
        assert!(!md.contains("Hidden draft"));

        // When already on 1.2.0, nothing newer is returned.
        let none = parse_releases_json(json, "1.2.0", false).unwrap();
        assert!(none.is_empty());

        // When prereleases are enabled, 1.3.0-rc.1 is returned.
        let pre = parse_releases_json(json, "1.2.0", true).unwrap();
        assert_eq!(pre.len(), 1);
        assert_eq!(pre[0].tag_name, "v1.3.0-rc.1");
    }
}

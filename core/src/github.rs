//! Shared REST cooldown and unauthenticated public GitHub release metadata.
use crate::{
    config::{write_atomic, Storage},
    error::{PatchVaultError, Result},
};
use chrono::Utc;
use reqwest::{
    blocking::Client,
    header::{HeaderMap, ACCEPT},
    StatusCode,
};
use scraper::{Html, Selector};
use serde_json::{json, Value};
use std::fs;

fn invalid(msg: &str) -> PatchVaultError {
    PatchVaultError::InvalidInput(msg.into())
}

fn retry_at(headers: &HeaderMap, now: i64) -> i64 {
    let number = |key: &str| headers.get(key)?.to_str().ok()?.parse::<i64>().ok();
    let retry = number("retry-after").map(|s| now.saturating_add(s));
    let reset = number("x-ratelimit-reset").filter(|_| number("x-ratelimit-remaining") == Some(0));
    retry
        .into_iter()
        .chain(reset)
        .max()
        .filter(|t| *t > now)
        .unwrap_or(now + 60)
}

pub struct Github<'a> {
    pub client: &'a Client,
    pub storage: &'a Storage,
    pub token: Option<&'a str>,
}
impl Github<'_> {
    pub fn api(&self, path: &str, raw: bool) -> Result<Option<Value>> {
        let file = self
            .storage
            .data_dir
            .join("cache")
            .join(if self.token.is_some() {
                "github-auth.retry"
            } else {
                "github-public.retry"
            });
        let now = Utc::now().timestamp();
        if fs::read_to_string(&file)
            .ok()
            .and_then(|s| s.parse::<i64>().ok())
            .is_some_and(|t| t > now)
        {
            return Err(PatchVaultError::GithubLimit);
        }
        let mut req = self
            .client
            .get(format!("https://api.github.com/{path}"))
            .header(
                ACCEPT,
                if raw {
                    "application/vnd.github.raw+json"
                } else {
                    "application/vnd.github+json"
                },
            )
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(token) = self.token {
            req = req.bearer_auth(token);
        }
        let resp = req.send()?;
        let h = resp.headers();
        let exhausted = h.get("x-ratelimit-remaining").is_some_and(|v| v == "0");
        let limited = resp.status() == StatusCode::TOO_MANY_REQUESTS
            || (resp.status() == StatusCode::FORBIDDEN
                && (exhausted || h.contains_key("retry-after")));
        if limited || exhausted {
            let _ = write_atomic(&file, retry_at(h, now).to_string().as_bytes(), false);
        }
        if limited {
            return Err(PatchVaultError::GithubLimit);
        }
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        Ok(Some(resp.error_for_status()?.json()?))
    }

    pub fn repositories(&self, owner: &str) -> Result<Vec<Value>> {
        let mut repos = vec![];
        for page in 1..=100 {
            let items = match self.api(
                &format!("users/{owner}/repos?per_page=100&sort=updated&page={page}"),
                false,
            ) {
                Err(PatchVaultError::GithubLimit) => return public_repos(self.client, owner),
                result => result?.ok_or_else(|| invalid("GitHub user not found"))?,
            };
            let items = items
                .as_array()
                .ok_or_else(|| invalid("Invalid repository list"))?;
            repos.extend_from_slice(items);
            if items.len() < 100 {
                break;
            }
        }
        Ok(repos)
    }

    pub fn release(&self, repo: &str, tag: Option<&str>) -> Result<Option<Value>> {
        let route = tag.map(|t| format!("tags/{t}")).unwrap_or("latest".into());
        match self.api(&format!("repos/{repo}/releases/{route}"), false) {
            Err(PatchVaultError::GithubLimit) => public_release(self.client, repo, tag).map(Some),
            Ok(None) if tag.is_none() => Ok(self
                .api(&format!("repos/{repo}/releases?per_page=1"), false)?
                .and_then(|v| v.get(0).cloned())),
            other => other,
        }
    }
}

fn css(s: &str) -> Selector {
    Selector::parse(s).unwrap()
}

fn public_repos(client: &Client, owner: &str) -> Result<Vec<Value>> {
    let mut repos = vec![];
    for page in 1..=100 {
        let html = client
            .get(format!(
                "https://github.com/{owner}?page={page}&tab=repositories"
            ))
            .send()?
            .error_for_status()?
            .text()?;
        let doc = Html::parse_document(&html);
        let before = repos.len();
        for row in doc.select(&css("li[itemprop=owns]")) {
            let Some(link) = row.select(&css("a[itemprop~=codeRepository]")).next() else {
                continue;
            };
            let Some((account, name)) = link
                .attr("href")
                .and_then(|v| v.strip_prefix('/'))
                .and_then(|v| v.split_once('/'))
            else {
                continue;
            };
            if !account.eq_ignore_ascii_case(owner) || name.contains('/') {
                continue;
            }
            let description = row
                .select(&css("p[itemprop=description]"))
                .next()
                .map(|d| d.text().collect::<String>().trim().to_owned());
            let topics: Vec<_> = row
                .select(&css("a[href^='/topics/']"))
                .filter_map(|a| a.attr("href")?.strip_prefix("/topics/"))
                .collect();
            repos.push(json!({"name":name,"description":description,"topics":topics}));
        }
        if repos.len() == before {
            return Err(invalid("Cannot read public GitHub repository list"));
        }
        if doc.select(&css("a.next_page")).next().is_none() {
            break;
        }
    }
    Ok(repos)
}

fn public_release(client: &Client, repo: &str, tag: Option<&str>) -> Result<Value> {
    let route = tag.map(|t| format!("tag/{t}")).unwrap_or("latest".into());
    let page = client
        .get(format!("https://github.com/{repo}/releases/{route}"))
        .send()?
        .error_for_status()?;
    let prefix = format!("/{repo}/releases/tag/");
    let path = page.url().path();
    let found = path
        .get(prefix.len()..)
        .filter(|s| !s.is_empty() && path[..prefix.len()].eq_ignore_ascii_case(&prefix))
        .ok_or_else(|| invalid("Unexpected GitHub release URL"))?
        .to_owned();
    let doc = Html::parse_document(&page.text()?);
    let notes = doc
        .select(&css("[data-test-selector=body-content]"))
        .next()
        .map(|n| n.text().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    let assets = client
        .get(format!(
            "https://github.com/{repo}/releases/expanded_assets/{found}"
        ))
        .send()?
        .error_for_status()?
        .text()?;
    Ok(json!({"tag_name":found,"body":notes,"assets":release_assets(repo,&found,&assets)}))
}

fn release_assets(repo: &str, tag: &str, html: &str) -> Vec<Value> {
    let prefix = format!("/{repo}/releases/download/{tag}/");
    let doc = Html::parse_fragment(html);
    let links = css("a[href]");
    let digests = css("span.Truncate-text");
    doc.select(&css("li"))
        .filter_map(|row| {
            let href = row.select(&links).next()?.attr("href")?;
            let name = href.get(prefix.len()..)?;
            if !href[..prefix.len()].eq_ignore_ascii_case(&prefix)
                || name.contains('/')
                || name.is_empty()
            {
                return None;
            }
            let digest = row
                .select(&digests)
                .flat_map(|n| n.text())
                .map(str::trim)
                .find(|s| s.starts_with("sha256:"));
            Some(json!({
                "name": name,
                "digest": digest,
                "browser_download_url": format!("https://github.com{href}")
            }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn respect_reset_and_retry_after() {
        let mut h = HeaderMap::new();
        h.insert("retry-after", "90".parse().unwrap());
        assert_eq!(retry_at(&h, 100), 190);
        h.insert("x-ratelimit-remaining", "0".parse().unwrap());
        h.insert("x-ratelimit-reset", "500".parse().unwrap());
        assert_eq!(retry_at(&h, 100), 500);
    }
    #[test]
    fn only_selected_release_assets_with_their_own_digest() {
        let rows = release_assets(
            "a/b",
            "v2",
            r#"<ul>
          <li><a href="/a/b/archive/refs/tags/v2.zip">source</a></li>
          <li><a href="/a/b/releases/download/v1/old.zip"></a></li>
          <li><a href="/a/b/releases/download/v2/a.zip"></a><span class="Truncate-text">sha256:abc</span></li>
          <li><a href="/a/b/releases/download/v2/b.zip"></a></li></ul>"#,
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["digest"], "sha256:abc");
        assert!(rows[1]["digest"].is_null());
    }
}
const PLUGIN_REPO: &str = "domainus/PatchVault";

pub(crate) fn version_numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.');
    let mut result = [0; 3];
    for n in &mut result {
        let part = parts.next()?;
        *n = part.parse().ok()?;
        if n.to_string() != part {
            return None;
        }
    }
    parts.next().is_none().then_some(result)
}

fn decky_release(row: &Value) -> Option<([u32; 3], Value)> {
    if row["draft"] == true || row["prerelease"] == true {
        return None;
    }
    let version = row["tag_name"].as_str()?.strip_prefix('v')?;
    let numbers = version_numbers(version)?;
    let url = format!(
        "https://github.com/{PLUGIN_REPO}/releases/download/v{version}/PatchVault-decky.zip"
    );
    let asset = row["assets"]
        .as_array()?
        .iter()
        .find(|a| a["name"] == "PatchVault-decky.zip" && a["browser_download_url"] == url)?;
    let digest = asset["digest"].as_str()?.strip_prefix("sha256:")?;
    if digest.len() != 64 || !digest.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let current = env!("CARGO_PKG_VERSION");
    let (base, dev) = current
        .split_once('-')
        .map_or((current, false), |(v, _)| (v, true));
    let order = numbers.cmp(&version_numbers(base)?);
    let action = if order.is_gt() || (order.is_eq() && dev) {
        "Update"
    } else if order.is_lt() {
        "Downgrade"
    } else {
        "Reinstall"
    };
    Some((
        numbers,
        json!({
            "version": version, "url":url, "sha256":digest, "action":action,
            "notes":row["body"].as_str().unwrap_or_default().chars().take(3000).collect::<String>()
        }),
    ))
}

pub fn plugin_releases(storage: &Storage) -> Result<Value> {
    let client = crate::publishers::build_http_client()?;
    let token = storage
        .find_account(&crate::models::AccountProvider::Github)?
        .and_then(|a| a.bearer_token);
    let github = Github {
        client: &client,
        storage,
        token: token.as_deref(),
    };
    let (rows, limited) =
        match github.api(&format!("repos/{PLUGIN_REPO}/releases?per_page=20"), false) {
            Err(PatchVaultError::GithubLimit) => {
                (vec![public_release(&client, PLUGIN_REPO, None)?], true)
            }
            result => (
                result?
                    .and_then(|r| r.as_array().cloned())
                    .unwrap_or_default(),
                false,
            ),
        };
    let mut releases: Vec<_> = rows.iter().filter_map(decky_release).collect();
    releases.sort_by_key(|(v, _)| std::cmp::Reverse(*v));
    if releases.is_empty() {
        return Err(invalid("No verified PatchVault releases available."));
    }
    Ok(
        json!({"current":env!("CARGO_PKG_VERSION"),"limited":limited,"releases":releases.into_iter().map(|(_,r)|r).collect::<Vec<_>>()}),
    )
}

#[cfg(test)]
mod updater_tests {
    use super::*;
    #[test]
    fn only_official_stable_decky_assets() {
        let mut entry = json!({"tag_name":"v0.1.10","assets":[{"name":"PatchVault-decky.zip","digest":format!("sha256:{}","a".repeat(64)),"browser_download_url":"https://github.com/domainus/PatchVault/releases/download/v0.1.10/PatchVault-decky.zip"}]});
        assert!(decky_release(&entry).unwrap().0 > version_numbers("0.1.9").unwrap());
        entry["prerelease"] = json!(true);
        assert!(decky_release(&entry).is_none());
        entry["prerelease"] = json!(false);
        entry["assets"][0]["browser_download_url"] =
            json!("https://example.com/PatchVault-decky.zip");
        assert!(decky_release(&entry).is_none());
        assert!(version_numbers("1.2.3-beta").is_none());
    }
}

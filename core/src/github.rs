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

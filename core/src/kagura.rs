//! Only construct English installer URLs on Kagura's own mirror.
use crate::{
    formats,
    models::PatchEntry,
    publishers::{resolve_patch_url, HTTP_USER_AGENT},
};
use reqwest::blocking::Client;
use std::{
    io::Read,
    time::{Duration, Instant},
};

const BASE: &str = "https://kaguraserver.com/KaguraGames/EN/patch/";

fn folder(appid: u32, title: &str) -> Option<String> {
    match appid {
        1933660 => return Some("Demons Roots".into()),
        2901150 => return Some("Yoru ga Kuru".into()),
        _ => {}
    }
    // Never drop a subtitle, edition or non-Latin words to force a match.
    let title = title.trim();
    if title.is_empty()
        || title.len() > 180
        || !title.chars().any(char::is_alphanumeric)
        || title
            .chars()
            .any(|c| c.is_control() || "/\\%?#".contains(c))
    {
        return None;
    }
    Some(title.to_owned())
}

pub fn matches_download(appid: u32, title: &str, filename: &str) -> bool {
    let Some(name) = folder(appid, title) else {
        return false;
    };
    let normalize = |s: &str| s.replace(['_', '-'], " ").to_lowercase();
    let file = normalize(filename);
    let Some(stem) = file.strip_suffix(".exe") else {
        return false;
    };
    let Some(suffix) = stem.strip_prefix(&format!("{} en patch", normalize(&name))) else {
        return false;
    };
    if suffix.is_empty() {
        return true;
    }
    let Some(v) = suffix.strip_prefix(" v") else {
        return false;
    };
    !v.is_empty()
        && v.split('.')
            .all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

fn prefix(name: &str) -> String {
    let mut url = url::Url::parse(BASE).unwrap();
    url.path_segments_mut()
        .unwrap()
        .pop_if_empty()
        .push(name)
        .push(&format!("{name} EN Patch v"));
    url.into()
}

fn version_of(link: &str, prefix: &str) -> Option<(u16, u16)> {
    let v = link.strip_prefix(prefix)?.strip_suffix(".exe")?;
    let (major, minor) = v.split_once('.')?;
    let version = (major.parse().ok()?, minor.parse().ok()?);
    (format!("{}.{:02}", version.0, version.1) == v).then_some(version)
}

pub fn newer(appid: u32, title: &str, old: &str) -> Option<PatchEntry> {
    let prefix = prefix(&folder(appid, title)?);
    let previous = version_of(old, &prefix)?;
    let latest = discover(appid, title, true)?;
    let version = version_of(latest.homepage.as_deref()?, &prefix)?;
    (version > previous).then_some(latest)
}

fn listed_version(body: &str, prefix: &str) -> Option<(u16, u16)> {
    body.split(['"', '\''])
        .filter_map(|link| version_of(link, prefix))
        .max()
}

fn product_version(client: &Client, title: &str, prefix: &str) -> Option<(u16, u16)> {
    let slug = title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase();
    if slug.is_empty() {
        return None;
    }
    let mut body = String::new();
    let page = client
        .get(format!("https://www.kaguragames.com/product/{slug}-patch/"))
        .send()
        .ok()?;
    if page.status() != 200 {
        return None;
    }
    page.take(2_000_001).read_to_string(&mut body).ok()?;
    if body.len() > 2_000_000 {
        return None;
    }
    listed_version(&body, prefix)
}

fn entry(appid: u32, title: &str, prefix: &str, version: (u16, u16)) -> Option<PatchEntry> {
    let v = format!("{}.{:02}", version.0, version.1);
    let mut patch =
        resolve_patch_url(&format!("{prefix}{v}.exe"), Some(appid), Some(title)).ok()?;
    patch.version = v;
    patch.sha256 = match (appid, version) {
        (1933660, (1, 3)) => Some(formats::DEMONS_103.into()),
        (2901150, (1, 5)) => Some(formats::YORU_105.into()),
        _ => None,
    };
    Some(patch)
}

pub fn discover(appid: u32, title: &str, updating: bool) -> Option<PatchEntry> {
    let prefix = prefix(&folder(appid, title)?);
    if !updating {
        // Preserve offline installs of releases with known hashes.
        match appid {
            1933660 => return entry(appid, title, &prefix, (1, 3)),
            2901150 => return entry(appid, title, &prefix, (1, 5)),
            _ => {}
        }
    }
    let client = Client::builder()
        .user_agent(HTTP_USER_AGENT)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let listed = product_version(&client, title, &prefix);
    // Missing files on Kagura's mirror return a 503 HTML maintenance page.
    // Limit requests to the common series when the product page is unavailable.
    let candidates = listed
        .into_iter()
        .chain((0..=10).rev().filter(|_| listed.is_none()).map(|n| (1, n)));
    for version in candidates {
        if Instant::now() >= deadline {
            break;
        }
        let res = client
            .head(format!("{prefix}{}.{:02}.exe", version.0, version.1))
            .send()
            .ok()?;
        if matches!(res.status().as_u16(), 404 | 503) {
            continue;
        }
        let mime = res
            .headers()
            .get("content-type")?
            .to_str()
            .ok()?
            .split(';')
            .next()?;
        if res.status() != 200
            || !matches!(
                mime,
                "application/x-msdownload"
                    | "application/octet-stream"
                    | "application/vnd.microsoft.portable-executable"
                    | "application/x-msdos-program"
            )
            || res
                .headers()
                .get("content-length")?
                .to_str()
                .ok()?
                .parse::<u64>()
                .ok()?
                < 1024
        {
            return None;
        }
        return entry(appid, title, &prefix, version);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_english_release_only() {
        let p = prefix("Blue Moon");
        assert_eq!(p, format!("{BASE}Blue%20Moon/Blue%20Moon%20EN%20Patch%20v"));
        let html = format!(r#"<a href="{p}1.09.exe"><a href='{p}1.12.exe'>"#);
        assert_eq!(listed_version(&html, &p), Some((1, 12)));
        for other in [
            html.replace("/EN/", "/CN/"),
            html.replace("Moon/", "Moon2/"),
            html.replace(".exe", ".exe.zip"),
            html.replace(".com/", ".com.example/"),
        ] {
            assert_eq!(listed_version(&other, &p), None);
        }
        assert!(folder(42, "../Moon").is_none());
        assert_eq!(folder(42, "Moon 2 Deluxe").unwrap(), "Moon 2 Deluxe");
    }
    #[test]
    fn local_files_match_exact_edition_and_language() {
        assert!(matches_download(42, "Moon 2", "Moon_2_EN_Patch_v1.12.exe"));
        for name in [
            "Moon EN Patch.exe",
            "Moon 2 CN Patch.exe",
            "Moon 2 DLC EN Patch.exe",
            "Moon 2 EN Patch v1.exe.part",
            "Moon 2 EN Patch v1.setup.exe",
        ] {
            assert!(!matches_download(42, "Moon 2", name));
        }
    }
    #[test]
    fn pinned_releases_work_offline() {
        for id in [1933660, 2901150] {
            assert!(discover(id, "localized", false).unwrap().sha256.is_some());
        }
    }
    #[test]
    #[ignore = "live publisher check, metadata only"]
    fn live_mirror() {
        let p = discover(2495450, "Winter Memories", false).unwrap();
        println!("{} {}", p.patch_name, p.version);
        assert!(p.patch_name.starts_with("Winter Memories EN Patch v"));
    }
}

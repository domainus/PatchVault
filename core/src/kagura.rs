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
    // Steam keeps punctuation that Kagura removes from Windows filenames.
    let title = title.replace([':', '?', '!'], "");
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
    if let Some((path, _)) = indexed(appid) {
        if let Some((_, exe)) = path.split_once('/') {
            if exe.ends_with(".exe")
                && exe
                    .replace(' ', "_")
                    .eq_ignore_ascii_case(&filename.replace(' ', "_"))
            {
                return true;
            }
        }
    }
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

// Steam AppID, byte length and exact publisher path. No executable data is bundled.
const CATALOG: &str = include_str!("kagura.tsv");

pub fn indexed(appid: u32) -> Option<(&'static str, u64)> {
    let key = appid.to_string();
    let (_, row) = CATALOG
        .lines()
        .filter_map(|s| s.split_once('\t'))
        .find(|(id, _)| *id == key)?;
    let (size, path) = row.split_once('\t')?;
    Some((path, size.parse().ok()?))
}

fn mirror(path: &str) -> Option<String> {
    let (folder, file) = path.split_once('/')?;
    if file.contains('/') || !matches!(file.rsplit_once('.')?.1, "exe" | "zip") {
        return None;
    }
    let mut url = url::Url::parse(BASE).ok()?;
    url.path_segments_mut()
        .ok()?
        .pop_if_empty()
        .push(folder)
        .push(file);
    Some(url.into())
}

fn numbers(v: &str) -> Option<Vec<u32>> {
    if v.is_empty() || v.len() > 25 {
        return None;
    }
    v.split('.')
        .map(|part| {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            part.parse().ok()
        })
        .collect()
}

// Keep the folder, language, filename, optional edition suffix and extension fixed.
fn parts(link: &str) -> Option<(&str, &str, &str)> {
    let pos = link
        .rfind("Patch%20v")
        .map(|p| p + 9)
        .or_else(|| link.rfind("Patch-v").map(|p| p + 7))?;
    let (prefix, rest) = link.split_at(pos);
    let end = rest
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(rest.len());
    let version = rest[..end].trim_end_matches('.');
    numbers(version)?;
    Some((prefix, version, &rest[version.len()..]))
}

fn matching_version<'a>(link: &'a str, pattern: &str) -> Option<&'a str> {
    let (prefix, _, suffix) = parts(pattern)?;
    let v = link.strip_prefix(prefix)?.strip_suffix(suffix)?;
    numbers(v)?;
    Some(v)
}

fn listed_version(body: &str, pattern: &str) -> Option<String> {
    body.split(['"', '\''])
        .filter_map(|link| matching_version(link, pattern))
        .max_by_key(|v| numbers(v))
        .map(str::to_owned)
}

fn product_page(client: &Client, title: &str) -> Option<String> {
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
    body.contains(BASE).then_some(body)
}

fn entry(appid: u32, title: &str, link: &str, size: u64) -> Option<PatchEntry> {
    let mut patch = resolve_patch_url(link, Some(appid), Some(title)).ok()?;
    patch.version = parts(link)?.1.into();
    patch.size_bytes = Some(size);
    patch.sha256 = match (appid, patch.version.as_str()) {
        (1078350, "1.07.0") => {
            Some("3883583c0251e066f1f677e45c622abfa184a9d8e4883ba019dac53b8d9b4e46".into())
        }
        (1227890, "3") => {
            Some("4912d4c92d7fbcd3ee21173eba7298af36dbcef1c84d0d61c93629d419a880e8".into())
        }
        (1933660, "1.03") => Some(formats::DEMONS_103.into()),
        (2901150, "1.05") => Some(formats::YORU_105.into()),
        _ => None,
    };
    Some(patch)
}

pub fn catalog_entry(appid: u32, title: &str) -> Option<PatchEntry> {
    let (path, size) = indexed(appid)?;
    entry(appid, title, &mirror(path)?, size)
}

fn client() -> Option<Client> {
    Client::builder()
        .user_agent(HTTP_USER_AGENT)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()
        .ok()
}

fn patterns(appid: u32, title: &str) -> Vec<String> {
    if let Some((path, _)) = indexed(appid) {
        return mirror(path).into_iter().collect();
    }
    let Some(name) = folder(appid, title) else {
        return vec![];
    };
    let dashed = name.replace(' ', "-");
    [
        format!("{name} EN Patch v1.00"),
        format!("{dashed}-EN-Patch-v1"),
    ]
    .into_iter()
    .flat_map(|stem| ["exe", "zip"].map(|ext| format!("{stem}.{ext}")))
    .filter_map(|file| mirror(&format!("{name}/{file}")))
    .collect()
}

fn from_page(body: &str, patterns: &[String]) -> Option<String> {
    let mut links = patterns.iter().filter_map(|pattern| {
        let v = listed_version(body, pattern)?;
        let (prefix, _, suffix) = parts(pattern)?;
        Some(format!("{prefix}{v}{suffix}"))
    });
    let first = links.next()?;
    links.next().is_none().then_some(first)
}

fn inspect(client: &Client, link: &str) -> Option<u64> {
    let res = client.head(link).send().ok()?;
    if res.status() != 200 {
        return None;
    }
    let mime = res
        .headers()
        .get("content-type")?
        .to_str()
        .ok()?
        .split(';')
        .next()?;
    let valid = if link.ends_with(".zip") {
        matches!(
            mime,
            "application/zip" | "application/octet-stream" | "application/x-zip-compressed"
        )
    } else {
        matches!(
            mime,
            "application/x-msdownload"
                | "application/octet-stream"
                | "application/vnd.microsoft.portable-executable"
                | "application/x-msdos-program"
        )
    };
    let size = res
        .headers()
        .get("content-length")?
        .to_str()
        .ok()?
        .parse::<u64>()
        .ok()?;
    (valid && size >= 1024).then_some(size)
}

// Persist only the mirror identity and size. Rebuild installation rules on use.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Release {
    link: String,
    size: u64,
}

impl Release {
    pub fn patch(&self, appid: u32, title: &str) -> Option<PatchEntry> {
        if !patterns(appid, title)
            .iter()
            .any(|p| matching_version(&self.link, p).is_some())
        {
            return None;
        }
        entry(appid, title, &self.link, self.size)
    }
}

fn next_revisions(link: &str) -> Option<Vec<String>> {
    let (prefix, v, suffix) = parts(link)?;
    let mut versions = Vec::new();
    let mut fields = v.split('.').collect::<Vec<_>>();
    while let Some(last) = fields.pop() {
        let next = last.parse::<u32>().ok()?.checked_add(1)?;
        let mut values = fields.clone();
        let change = format!("{next:0width$}", width = last.len());
        values.push(&change);
        let revision = values.join(".");
        let rest = v
            .split('.')
            .skip(values.len())
            .map(|x| format!(".{}", "0".repeat(x.len())))
            .collect::<String>();
        versions.push(format!("{prefix}{revision}{rest}{suffix}"));
    }
    Some(versions)
}

fn remote(appid: u32, title: &str, baseline: Option<&str>) -> Option<Release> {
    let mut choices = patterns(appid, title);
    if let Some(old) = baseline {
        choices.retain(|p| matching_version(old, p).is_some());
    }
    let pattern = choices.first()?;
    let client = client()?;
    let deadline = Instant::now() + Duration::from_secs(8);
    let candidates = if let Some(page) = product_page(&client, title) {
        vec![from_page(&page, &choices)?]
    } else if let Some(old) = baseline {
        next_revisions(old)?
    } else {
        // New titles can predate our index. Try standard launch filenames first.
        let (prefix, _, suffix) = parts(pattern)?;
        let mut links: Vec<_> = (1..=10)
            .rev()
            .map(|n| format!("{prefix}1.{n:02}{suffix}"))
            .collect();
        links.extend(choices.clone());
        links
    };
    for link in candidates {
        if Instant::now() >= deadline {
            break;
        }
        if let Some(old) = baseline {
            if numbers(parts(&link)?.1) <= numbers(parts(old)?.1) {
                continue;
            }
        }
        if let Some(size) = inspect(&client, &link) {
            return Some(Release { link, size });
        }
    }
    None
}

pub fn discover(appid: u32, title: &str) -> Option<Release> {
    let saved = indexed(appid).and_then(|(path, size)| {
        Some(Release {
            link: mirror(path)?,
            size,
        })
    });
    remote(appid, title, saved.as_ref().map(|r| r.link.as_str())).or(saved)
}

pub fn newer(appid: u32, title: &str, old: &str) -> Option<PatchEntry> {
    if !old.starts_with(BASE) {
        return None;
    }
    if let Some(patch) = catalog_entry(appid, title) {
        let previous = matching_version(old, patch.homepage.as_deref()?)?;
        if numbers(&patch.version) > numbers(previous) {
            return Some(patch);
        }
    }
    remote(appid, title, Some(old))?.patch(appid, title)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_release_needs_no_index_entry() {
        let options = patterns(42, "New Game 2!");
        let link = mirror("New Game 2/New-Game-2-EN-Patch-v12.04.7.zip").unwrap();
        let page = format!(r#"<a href="{link}">Mirror 1</a>"#);
        assert_eq!(from_page(&page, &options).unwrap(), link);
        assert!(from_page(&page, &patterns(42, "New Game")).is_none());
        assert!(from_page(
            &format!(r#"{page}<a href="{}">exe</a>"#, options[0]),
            &options
        )
        .is_none());
        let revisions = next_revisions(&link).unwrap();
        assert!(revisions[0].ends_with("v12.04.8.zip"));
        assert!(revisions[1].ends_with("v12.05.0.zip"));
        assert!(revisions[2].ends_with("v13.00.0.zip"));
    }
    #[test]
    fn exact_english_release_only() {
        let p = format!("{BASE}Blue%20Moon/Blue%20Moon%20EN%20Patch%20v");
        let pattern = format!("{p}1.00.exe");
        assert_eq!(
            folder(4233940, "Hustle Battle: Card Gamers").unwrap(),
            "Hustle Battle Card Gamers"
        );
        let html = format!(r#"<a href="{p}1.09.exe"><a href='{p}1.12.exe'>"#);
        assert_eq!(listed_version(&html, &pattern).as_deref(), Some("1.12"));
        for other in [
            html.replace("/EN/", "/CN/"),
            html.replace("Moon/", "Moon2/"),
            html.replace(".exe", ".exe.zip"),
            html.replace(".com/", ".com.example/"),
        ] {
            assert_eq!(listed_version(&other, &pattern), None);
        }
        assert!(folder(42, "../Moon").is_none());
        assert_eq!(folder(42, "Moon 2 Deluxe").unwrap(), "Moon 2 Deluxe");
    }
    #[test]
    fn catalog_round_trip() {
        let mut ids = std::collections::HashSet::new();
        let mut paths = std::collections::HashSet::new();
        for row in CATALOG.lines() {
            let id = row.split_once('\t').unwrap().0.parse::<u32>().unwrap();
            let (path, size) = indexed(id).unwrap();
            assert!(ids.insert(id) && paths.insert(path));
            assert!(size > 1024 && path.split('/').count() == 2 && !path.contains(".."));
            assert!(path.contains(" EN Patch v") || path.contains("-EN-Patch-v"));
            let patch = catalog_entry(id, "localized").unwrap();
            assert_eq!(patch.steam_appid, Some(id));
            assert_eq!(patch.size_bytes, Some(size));
            let url = patch.homepage.unwrap();
            assert!(url.starts_with(BASE));
            assert_eq!(matching_version(&url, &url), Some(patch.version.as_str()));
        }
        assert!(ids.len() >= 222);
        assert!(indexed(712840).is_none());
        for (id, v) in [(1078350, "1.07.0"), (1227890, "3"), (2495450, "1.08")] {
            assert_eq!(catalog_entry(id, "localized").unwrap().version, v);
        }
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
    fn updates_keep_the_edition_and_language() {
        let base = mirror("Game/Game EN Patch v1.09.1 with Cosplay DLC.exe").unwrap();
        assert_eq!(
            matching_version(&base.replace("1.09.1", "1.10.0"), &base),
            Some("1.10.0")
        );
        assert!(matching_version(&base.replace("%20with%20Cosplay%20DLC", ""), &base).is_none());
        let old = mirror("Summer Memories/Summer-Memories-EN-Patch-v2.exe").unwrap();
        assert_eq!(newer(1227890, "localized", &old).unwrap().version, "3");
        assert!(newer(1227890, "localized", &old.replace("EN-", "CN-")).is_none());
    }
    #[test]
    fn pinned_releases_work_offline() {
        for id in [1933660, 2901150, 1078350, 1227890] {
            assert!(catalog_entry(id, "localized").unwrap().sha256.is_some());
        }
    }
    #[test]
    #[ignore = "live publisher check, metadata only"]
    fn live_no_index() {
        // A synthetic ID prevents the embedded Winter Memories mapping from participating.
        assert!(indexed(42).is_none());
        let release = discover(42, "Winter Memories").unwrap();
        let patch = release.patch(42, "Winter Memories").unwrap();
        assert!(numbers(&patch.version) >= numbers("1.08"));
        println!("{} / {} bytes", patch.patch_name, patch.size_bytes.unwrap());
    }
    #[test]
    #[ignore = "live publisher check, metadata only"]
    fn live_mirror() {
        let p = discover(2495450, "Winter Memories")
            .unwrap()
            .patch(2495450, "Winter Memories")
            .unwrap();
        let r = client().unwrap().head(p.homepage.unwrap()).send().unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(
            r.headers()["content-length"]
                .to_str()
                .unwrap()
                .parse::<u64>()
                .unwrap(),
            p.size_bytes.unwrap()
        );
        assert!(p.patch_name.starts_with("Winter Memories EN Patch v"));
    }
}

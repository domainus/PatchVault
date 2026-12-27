//! Resolve a single exact Steam title from the publisher listing.
use crate::error::{PatchVaultError, Result};
use crate::models::{PatchCategory, PatchEntry, SteamGame};
use crate::publishers::{resolve_patch_url, HTTP_USER_AGENT};
use reqwest::{blocking::Client, header, redirect::Policy};
use std::time::Duration;

pub const HOME: &str = "https://patch.moe/";
const CDN: &str = "https://download.patch.moe/";

fn find_zip<'a>(html: &'a str, title: &str) -> Option<&'a str> {
    let mut rows = html.split("</tr>").filter_map(|row| {
        let (_, rest) = row.split_once("<td class=\"title\">")?;
        let (name, rest) = rest.split_once("</td>")?;
        (name.trim().replace("&amp;", "&").to_lowercase() == title.trim().to_lowercase())
            .then_some(rest)
    });
    let row = rows.next()?;
    if rows.next().is_some() {
        return None;
    }
    let mut links = row.split("<a download href=\"").skip(1);
    let link = links.next()?.split_once('"')?.0.trim();
    let file = link.strip_prefix(CDN)?;
    (links.next().is_none()
        && file.ends_with(".zip")
        && file
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)))
    .then_some(link)
}

pub fn resolve(game: &SteamGame) -> Result<PatchEntry> {
    let client = Client::builder()
        .user_agent(HTTP_USER_AGENT)
        .timeout(Duration::from_secs(10))
        .redirect(Policy::none())
        .build()?;
    let response = client
        .get(format!("{HOME}?flag=1"))
        .send()?
        .error_for_status()?;
    let session = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok()?.split(';').next())
        .find(|v| v.starts_with("PHPSESSID="))
        .ok_or_else(|| {
            PatchVaultError::InvalidInput("Open patch.moe to review this release".into())
        })?;
    let html = client
        .get(HOME)
        .header(header::COOKIE, session)
        .send()?
        .error_for_status()?
        .text()?;
    let link = find_zip(&html, &game.name).ok_or_else(|| {
        PatchVaultError::InvalidInput(
            "No unique Shiravune ZIP for this edition. Check the publisher page.".into(),
        )
    })?;
    let mut patch = resolve_patch_url(link, Some(game.appid), Some(&game.name))?;
    patch.id = format!("shiravune-{}", patch.id);
    patch.patch_name = format!("{} — 18+ Patch", game.name);
    patch.category = Some(PatchCategory::Adult18);
    patch.description = "English Steam edition. Check save compatibility before installing.".into();
    patch.homepage = Some(HOME.into());
    Ok(patch)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selects_only_one_exact_publisher_zip() {
        let row = "<tr><td class=\"title\">Blue Moon</td><td><a download href=\"https://download.patch.moe/Moon_EN.zip\n\">DLC</a></td></tr>";
        assert_eq!(
            find_zip(row, "BLUE MOON"),
            Some("https://download.patch.moe/Moon_EN.zip")
        );
        assert!(find_zip(row, "Blue").is_none());
        assert!(find_zip(&row.repeat(2), "Blue Moon").is_none());
        assert!(find_zip(&row.replace("patch.moe", "other.test"), "Blue Moon").is_none());
        assert!(find_zip(&row.replace(".zip", ".exe"), "Blue Moon").is_none());
    }
}

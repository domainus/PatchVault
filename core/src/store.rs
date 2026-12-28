//! Steam identifies the publisher. A storefront search is never an installable patch.
use crate::{error::Result, publishers::build_http_client};
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Serialize, Deserialize, Clone)]
pub struct Parent {
    pub appid: String,
    pub name: String,
}

#[derive(Deserialize, Default)]
pub struct Listing {
    pub name: String,
    #[serde(default)]
    pub publishers: Vec<String>,
    pub fullgame: Option<Parent>,
}

pub fn lookup(appid: u32) -> Result<Listing> {
    let response: serde_json::Value = build_http_client()?
        .get("https://store.steampowered.com/api/appdetails")
        .query(&[
            ("appids", appid.to_string()),
            ("l", "english".into()),
            ("filters", "basic,publishers".into()),
        ])
        .timeout(Duration::from_secs(5))
        .send()?
        .error_for_status()?
        .json()?;
    let entry = &response[appid.to_string()];
    if entry["success"] != true {
        return Ok(Listing::default());
    }
    Ok(serde_json::from_value(entry["data"].clone())?)
}

#[derive(Serialize, Deserialize)]
pub struct Portal {
    pub publisher: String,
    pub url: String,
    #[serde(default)]
    pub instructions: bool,
}

impl Listing {
    pub fn shiravune(&self) -> bool {
        self.publishers
            .iter()
            .any(|s| s.eq_ignore_ascii_case("Shiravune"))
    }
    pub fn portals(&self) -> Vec<Portal> {
        let mut links = vec![];
        for publisher in &self.publishers {
            let (label, base, search) = match publisher.to_lowercase().as_str() {
                "kagura games" => ("Kagura Games", "https://www.kaguragames.com/", true),
                "sekai project" | "denpasoft" => ("Denpasoft", "https://denpasoft.com/", true),
                "jast usa" | "jast" => ("JAST USA", "https://jastusa.com/my-account", false),
                "mangagamer" | "manga gamer" => {
                    ("MangaGamer", "https://www.mangagamer.com/", false)
                }
                "nekonyan" | "nekonyan ltd." | "nekonyan ltd" => {
                    ("NekoNyan", crate::nekonyan::HOME, false)
                }
                "shiravune" => ("Shiravune", crate::shiravune::HOME, false),
                "johren" => ("Johren", "https://www.johren.games/", false),
                _ => continue,
            };
            let mut url = url::Url::parse(base).unwrap();
            if search {
                url.query_pairs_mut()
                    .append_pair("post_type", "product")
                    .append_pair("s", &format!("{} Patch", self.name));
            }
            if !links.iter().any(|p: &Portal| p.publisher == label) {
                links.push(Portal {
                    publisher: label.into(),
                    url: url.into(),
                    instructions: false,
                });
            }
        }
        links
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "live Steam Store metadata"]
    fn live_parent() {
        let listing = lookup(1390150).unwrap();
        let parent = listing.fullgame.unwrap();
        assert_eq!(parent.appid, "1227890");
        assert_eq!(parent.name, "Summer Memories");
    }
    #[test]
    fn portal_is_publisher_scoped() {
        let listing = Listing {
            name: "Moon & Sun #2".into(),
            fullgame: None,
            publishers: vec![
                "Kagura Games".into(),
                "Kagura Games".into(),
                "Fake Shiravune".into(),
            ],
        };
        assert!(!listing.shiravune());
        let links = listing.portals();
        assert_eq!(links.len(), 1);
        assert_eq!(
            links[0].url,
            "https://www.kaguragames.com/?post_type=product&s=Moon+%26+Sun+%232+Patch"
        );
    }
}

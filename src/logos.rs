//! Catalogues de logos et d'images (données embarquées depuis `assets/`).

use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logo {
    pub symbol: String,
    pub name: String,
    pub logo: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LogoEntry {
    pub key: String,
    pub name: String,
    pub symbol: Option<String>,
    pub logo: String,
    pub category: Option<String>,
    pub sector: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RealImageEntry {
    pub key: String,
    pub name: String,
    pub image: String,
    pub category: Option<String>,
    pub anime: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct LogosCatalog {
    pub crypto: Vec<LogoEntry>,
    pub companies: Vec<LogoEntry>,
    pub misc: Vec<LogoEntry>,
    pub pokemon: Vec<LogoEntry>,
    pub anime: Vec<LogoEntry>,
    pub steam: Vec<LogoEntry>,
    pub devops: Vec<LogoEntry>,
    pub esport: Vec<LogoEntry>,
    pub videogame: Vec<LogoEntry>,
    pub party: Vec<LogoEntry>,
    pub simpleicons: Vec<LogoEntry>,
    pub themes: Vec<LogoEntry>,
}

#[derive(Debug, Deserialize)]
pub struct RealImagesCatalog {
    pub abstract_images: Vec<RealImageEntry>,
    pub anime_images: Vec<RealImageEntry>,
    pub animals: Vec<RealImageEntry>,
    pub architecture: Vec<RealImageEntry>,
    pub art: Vec<RealImageEntry>,
    pub business: Vec<RealImageEntry>,
    pub cyberpunk: Vec<RealImageEntry>,
    pub devops_images: Vec<RealImageEntry>,
    pub esport_images: Vec<RealImageEntry>,
    pub fashion: Vec<RealImageEntry>,
    pub food: Vec<RealImageEntry>,
    pub nature: Vec<RealImageEntry>,
    pub neon: Vec<RealImageEntry>,
    pub night: Vec<RealImageEntry>,
    pub people: Vec<RealImageEntry>,
    pub space: Vec<RealImageEntry>,
    pub sports: Vec<RealImageEntry>,
    pub technology: Vec<RealImageEntry>,
    pub travel: Vec<RealImageEntry>,
    pub vintage: Vec<RealImageEntry>,
    pub wallpaper: Vec<RealImageEntry>,
    pub tech_ai: Vec<RealImageEntry>,
    pub development: Vec<RealImageEntry>,
    pub science: Vec<RealImageEntry>,
    pub finance_images: Vec<RealImageEntry>,
    pub gaming: Vec<RealImageEntry>,
    pub lifestyle: Vec<RealImageEntry>,
    pub real_images: Vec<RealImageEntry>,
}

#[derive(Deserialize)]
struct RawRealImagesCatalog {
    #[serde(rename = "abstract")]
    abstract_images: Vec<RealImageEntry>,
    anime_images: Vec<RealImageEntry>,
    animals: Vec<RealImageEntry>,
    architecture: Vec<RealImageEntry>,
    art: Vec<RealImageEntry>,
    business: Vec<RealImageEntry>,
    cyberpunk: Vec<RealImageEntry>,
    devops_images: Vec<RealImageEntry>,
    esport_images: Vec<RealImageEntry>,
    fashion: Vec<RealImageEntry>,
    food: Vec<RealImageEntry>,
    nature: Vec<RealImageEntry>,
    neon: Vec<RealImageEntry>,
    night: Vec<RealImageEntry>,
    people: Vec<RealImageEntry>,
    space: Vec<RealImageEntry>,
    sports: Vec<RealImageEntry>,
    technology: Vec<RealImageEntry>,
    travel: Vec<RealImageEntry>,
    vintage: Vec<RealImageEntry>,
    wallpaper: Vec<RealImageEntry>,
    tech_ai: Vec<RealImageEntry>,
    development: Vec<RealImageEntry>,
    science: Vec<RealImageEntry>,
    finance_images: Vec<RealImageEntry>,
    gaming: Vec<RealImageEntry>,
    lifestyle: Vec<RealImageEntry>,
    real_images: Vec<RealImageEntry>,
}

struct LogosIndex {
    catalog: LogosCatalog,
    crypto_by_key: HashMap<String, usize>,
    all_urls: HashSet<String>,
}

const TRUSTED_DOMAINS: &[&str] = &[
    "cdn.simpleicons.org",
    "simpleicons.org",
    "img.icons凉tern.io",
    "assets.coingecko.com",
    "cryptologos.cc",
    "cryptoicons.org",
    "images.unsplash.com",
    "unsplash.com",
    "picsum.photos",
    "cdn.discordapp.com",
    "media.discordapp.net",
    "pbs.twimg.com",
    "abs.twimg.com",
    "platform-lookaside.fbsbx.com",
    "i.imgur.com",
    "imgur.com",
    "i.postimg.cc",
    "postimages.org",
    "upload.wikimedia.org",
    "commons.wikimedia.org",
    "raw.githubusercontent.com",
    "github.com",
    "avatars.githubusercontent.com",
    "cdn.jsdelivr.net",
    "cdnjs.cloudflare.com",
    "unpkg.com",
    "asset.hqemoji.com",
    "twemoji.maxcdn.com",
];

static LOGOS_INDEX: LazyLock<LogosIndex> = LazyLock::new(|| {
    let catalog: LogosCatalog =
        serde_json::from_str(include_str!("../assets/logos.json")).expect("assets/logos.json valide");
    let crypto_by_key = catalog
        .crypto
        .iter()
        .enumerate()
        .map(|(i, entry)| (entry.key.clone(), i))
        .collect();
    let mut all_urls = HashSet::new();
    for list in [
        &catalog.crypto,
        &catalog.companies,
        &catalog.misc,
        &catalog.themes,
        &catalog.pokemon,
        &catalog.anime,
        &catalog.steam,
        &catalog.devops,
        &catalog.esport,
        &catalog.videogame,
        &catalog.party,
        &catalog.simpleicons,
    ] {
        for entry in list {
            all_urls.insert(entry.logo.clone());
        }
    }
    LogosIndex { catalog, crypto_by_key, all_urls }
});

static REAL_IMAGES_CATALOG: LazyLock<RealImagesCatalog> = LazyLock::new(|| {
    let raw: RawRealImagesCatalog = serde_json::from_str(include_str!("../assets/real_images.json"))
        .expect("assets/real_images.json valide");
    RealImagesCatalog {
        abstract_images: raw.abstract_images,
        anime_images: raw.anime_images,
        animals: raw.animals,
        architecture: raw.architecture,
        art: raw.art,
        business: raw.business,
        cyberpunk: raw.cyberpunk,
        devops_images: raw.devops_images,
        esport_images: raw.esport_images,
        fashion: raw.fashion,
        food: raw.food,
        nature: raw.nature,
        neon: raw.neon,
        night: raw.night,
        people: raw.people,
        space: raw.space,
        sports: raw.sports,
        technology: raw.technology,
        travel: raw.travel,
        vintage: raw.vintage,
        wallpaper: raw.wallpaper,
        tech_ai: raw.tech_ai,
        development: raw.development,
        science: raw.science,
        finance_images: raw.finance_images,
        gaming: raw.gaming,
        lifestyle: raw.lifestyle,
        real_images: raw.real_images,
    }
});

pub fn logos_catalog() -> &'static LogosCatalog {
    &LOGOS_INDEX.catalog
}

pub fn real_images_catalog() -> &'static RealImagesCatalog {
    &REAL_IMAGES_CATALOG
}

/// Résultat d'une recherche de logo par symbole (ordre identique à `getImageUrl` / `getUniversalLogo`).
pub struct ResolvedLogo {
    pub name: &'static str,
    pub url: &'static str,
    pub kind: String,
}

/// Recherche un symbole dans toutes les tables de logos, dans l'ordre exact de Node.
pub fn lookup_logo(symbol: &str) -> Option<ResolvedLogo> {
    let upper: String = symbol
        .to_uppercase()
        .chars()
        .filter(|c| *c != '-' && *c != '_' && !c.is_whitespace())
        .collect();
    let cat = logos_catalog();

    if let Some(e) = cat.crypto.iter().find(|e| e.key == upper) {
        return Some(ResolvedLogo { name: &e.name, url: &e.logo, kind: "crypto".to_string() });
    }
    if let Some(e) = cat.companies.iter().find(|e| e.key == upper) {
        return Some(ResolvedLogo { name: &e.name, url: &e.logo, kind: "company".to_string() });
    }
    if let Some(e) = cat.misc.iter().find(|e| e.key == upper) {
        let kind = e.category.as_deref().unwrap_or_default().to_lowercase();
        return Some(ResolvedLogo { name: &e.name, url: &e.logo, kind });
    }
    for (list, kind) in [
        (&cat.pokemon, "pokemon"),
        (&cat.anime, "anime"),
        (&cat.steam, "steam"),
        (&cat.devops, "devops"),
        (&cat.esport, "esport"),
        (&cat.videogame, "videogame"),
        (&cat.party, "party"),
        (&cat.simpleicons, "simpleicons"),
        (&cat.themes, "theme"),
    ] {
        if let Some(e) = list.iter().find(|e| e.key == upper) {
            return Some(ResolvedLogo { name: &e.name, url: &e.logo, kind: kind.to_string() });
        }
    }
    None
}

/// `getCryptoInfo(symbol)`.
pub fn crypto_info(symbol: &str) -> Option<Logo> {
    // En JS, String.prototype.replace(str, '') ne remplace que la première occurrence.
    let upper = symbol
        .to_uppercase()
        .replacen('-', "", 1)
        .replacen("USDT", "", 1)
        .replacen("USD", "", 1)
        .replacen("PERP", "", 1)
        .replacen("BMEX", "", 1)
        .replacen("CME", "", 1);
    let idx = *LOGOS_INDEX.crypto_by_key.get(&upper)?;
    let entry = &LOGOS_INDEX.catalog.crypto[idx];
    Some(Logo {
        symbol: entry.symbol.clone().unwrap_or_else(|| entry.key.to_lowercase()),
        name: entry.name.clone(),
        logo: entry.logo.clone(),
    })
}

/// `isLocalLogoUrl(url)` de embeds.ts.
pub fn is_local_logo_url(url: &str) -> bool {
    if url.is_empty() {
        return false;
    }
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    if let Some(host) = parsed.host_str() {
        let host = host.to_ascii_lowercase();
        if TRUSTED_DOMAINS
            .iter()
            .any(|d| host == *d || host.ends_with(&format!(".{d}")))
        {
            return true;
        }
    }
    LOGOS_INDEX.all_urls.contains(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogues_charges_et_complets() {
        let logos = logos_catalog();
        assert_eq!(logos.crypto.len(), 77);
        assert_eq!(logos.companies.len(), 146);
        assert_eq!(logos.misc.len(), 128);
        assert_eq!(logos.simpleicons.len(), 633);
        let real = real_images_catalog();
        assert_eq!(real.real_images.len(), 531);
        assert_eq!(real.cyberpunk.len(), 17);
    }

    #[test]
    fn crypto_info_normalisation() {
        let btc = crypto_info("btc-usdt").unwrap();
        assert_eq!(btc.name, "Bitcoin");
        assert_eq!(btc.symbol, "btc");
        assert!(btc.logo.contains("bitcoin.png"));

        let eth = crypto_info("ETHPERP").unwrap();
        assert_eq!(eth.name, "Ethereum");
        assert!(crypto_info("UNKNOWN_COIN").is_none());
    }

    #[test]
    fn lookup_logo_priorite_et_normalisation() {
        let btc = lookup_logo("b-t_c ").unwrap();
        assert_eq!(btc.name, "Bitcoin");
        assert_eq!(btc.kind, "crypto");

        let aapl = lookup_logo("aapl").unwrap();
        assert_eq!(aapl.name, "Apple");
        assert_eq!(aapl.kind, "company");

        let discord = lookup_logo("discord").unwrap();
        assert_eq!(discord.kind, "social");
    }

    #[test]
    fn is_local_logo_url_cdn_et_base() {
        assert!(!is_local_logo_url(""));
        assert!(!is_local_logo_url("not-a-url"));
        assert!(is_local_logo_url("https://cdn.simpleicons.org/rust/256.png"));
        assert!(is_local_logo_url("https://sub.cdn.discordapp.com/attachments/1/2/a.png"));
        // Clearbit n'est pas dans TRUSTED_DOMAINS, mais présent dans COMPANY_LOGOS.
        assert!(is_local_logo_url("https://logo.clearbit.com/biontech.de"));
        assert!(!is_local_logo_url("https://example.com/evil.png"));
    }
}

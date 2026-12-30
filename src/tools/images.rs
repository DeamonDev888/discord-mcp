//! Outil MCP `list_images` : logos locaux, photos Unsplash thématiques et Picsum.

use crate::{
    Result, js,
    logos::{LogoEntry, RealImageEntry, logos_catalog, lookup_logo, real_images_catalog},
};
use chrono::Utc;
use serde::Serialize;
use serde_json::Value;

const PICSUM_BASE_URL: &str = "https://picsum.photos";

const THEMATIC_CATEGORIES: &[&str] = &[
    "anime_images",
    "cyberpunk",
    "devops_images",
    "nature",
    "esport_images",
    "real_images",
    "abstract",
    "animals",
    "architecture",
    "art",
    "business",
    "fashion",
    "food",
    "neon",
    "night",
    "people",
    "space",
    "sports",
    "technology",
    "travel",
    "vintage",
    "wallpaper",
    "tech_ai",
    "development",
    "science",
    "finance_images",
    "gaming",
    "lifestyle",
];

#[derive(Clone, Copy)]
struct PicsumConfig {
    width: u32,
    height: u32,
    blur: Option<u32>,
    grayscale: bool,
}

#[derive(Clone, Copy)]
struct GifConfig {
    width: u32,
    height: u32,
    blur: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImageKind {
    Logo,
    Photo,
    Gif,
}

#[derive(Debug, Clone, Serialize)]
struct ImageItem {
    symbol: String,
    name: String,
    url: String,
    #[serde(rename = "type")]
    kind: String,
    mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    sector: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
}

pub fn list_images(args: &Value) -> Result<String> {
    let seed_base = Utc::now().timestamp_millis();
    Ok(list_images_with_seed(args, seed_base))
}

fn list_images_with_seed(args: &Value, seed_base: i64) -> String {
    let mut mode = js::text(args, "mode").unwrap_or("auto");
    let limit = js::uint(args, "limit").filter(|&n| n > 0).unwrap_or(20) as usize;
    let category = js::text(args, "category").unwrap_or("all");
    let sector = js::text(args, "sector").unwrap_or("all");
    let subcategory = js::text(args, "subcategory").unwrap_or("all");
    let search = js::text(args, "search").unwrap_or("");
    let format = js::text(args, "format").unwrap_or("list");

    let symbols: Vec<&str> = match args.get("symbols") {
        Some(Value::String(s)) if !s.is_empty() => vec![s.as_str()],
        Some(Value::Array(arr)) => arr.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };

    if mode == "auto" {
        mode = if THEMATIC_CATEGORIES.contains(&category) { "real" } else { "logo" };
    }

    match mode {
        "real" => {
            let results = get_all_images(category, sector, subcategory, search, limit, "photo");
            if results.is_empty() {
                return format!(
                    "❌ Aucune image trouvée pour la catégorie \"{category}\"\n\n💡 Catégories disponibles: {}",
                    THEMATIC_CATEGORIES.join(", ")
                );
            }
            format_results(&results, format, None, ImageKind::Photo)
        }
        "logo" => {
            if !symbols.is_empty() {
                let results: Vec<ImageItem> = symbols
                    .iter()
                    .filter_map(|symbol| {
                        let found = lookup_logo(symbol)?;
                        Some(ImageItem {
                            symbol: symbol.to_uppercase(),
                            name: found.name.to_string(),
                            url: found.url.to_string(),
                            kind: found.kind,
                            mode: "logo".to_string(),
                            sector: None,
                            source: None,
                        })
                    })
                    .collect();

                if results.is_empty() {
                    return format!(
                        "❌ Aucun logo trouvé pour: {}\n\n💡 Astuce: Utilisez mode: \"photo\" pour des images aléatoires ou mode: \"real\" pour des images thématiques.",
                        symbols.join(", ")
                    );
                }

                let single = (symbols.len() == 1).then_some(symbols[0]);
                return format_results(&results, format, single, ImageKind::Logo);
            }

            let results = get_all_images(category, sector, subcategory, search, limit, "logo");
            if results.is_empty() {
                return "❌ Aucun logo trouvé avec ces critères".to_string();
            }
            format_results(&results, format, None, ImageKind::Logo)
        }
        "photo" => {
            if THEMATIC_CATEGORIES.contains(&category) {
                let cat_name = category.replacen('_', " ", 1);
                return format!(
                    "⚠️ ATTENTION: Vous utilisez mode: \"photo\" pour la catégorie \"{cat_name}\"\n\n💡 Les images seront ALEATOIRES (Picsum), pas thématiques !\n\n✅ Solution: Utilisez mode: \"auto\" ou mode: \"real\" pour les vraies images Unsplash thématiques."
                );
            }

            if !symbols.is_empty() {
                let results: Vec<ImageItem> = symbols
                    .iter()
                    .map(|symbol| {
                        let upper = symbol.to_uppercase();
                        let cfg = symbol_to_picsum(&upper);
                        let seed = format!("{upper}{seed_base}");
                        ImageItem {
                            symbol: upper,
                            name: format!("{symbol} photo"),
                            url: build_picsum_url(&seed, cfg),
                            kind: "photo".to_string(),
                            mode: "photo".to_string(),
                            sector: None,
                            source: None,
                        }
                    })
                    .collect();
                let single = (symbols.len() == 1).then_some(symbols[0]);
                return format_results(&results, format, single, ImageKind::Photo);
            }

            let cfg = if category != "all" {
                category_to_picsum(category)
            } else {
                PicsumConfig { width: 800, height: 400, blur: None, grayscale: false }
            };
            let results: Vec<ImageItem> = (0..limit)
                .map(|i| {
                    let seed = format!("{category}_{}", seed_base + i as i64);
                    ImageItem {
                        symbol: format!("PHOTO_{}", i + 1),
                        name: format!("Photo {}", i + 1),
                        url: build_picsum_url(&seed, cfg),
                        kind: "photo".to_string(),
                        mode: "photo".to_string(),
                        sector: None,
                        source: None,
                    }
                })
                .collect();
            format_results(&results, format, None, ImageKind::Photo)
        }
        "gif" => {
            if !symbols.is_empty() {
                let results: Vec<ImageItem> = symbols
                    .iter()
                    .map(|symbol| {
                        let upper = symbol.to_uppercase();
                        let cfg = symbol_to_gif(&upper);
                        let seed = format!("{upper}_gif_{seed_base}");
                        ImageItem {
                            symbol: upper,
                            name: format!("{symbol} image"),
                            url: format!("{PICSUM_BASE_URL}/seed/{seed}/{}/{}?blur={}", cfg.width, cfg.height, cfg.blur),
                            kind: "gif".to_string(),
                            mode: "gif".to_string(),
                            sector: None,
                            source: None,
                        }
                    })
                    .collect();
                let single = (symbols.len() == 1).then_some(symbols[0]);
                return format_results(&results, format, single, ImageKind::Gif);
            }

            let cfg = if category != "all" {
                category_to_gif(category)
            } else {
                GifConfig { width: 600, height: 300, blur: 2 }
            };
            let results: Vec<ImageItem> = (0..limit)
                .map(|i| {
                    let seed = format!("{category}_{}", seed_base + i as i64);
                    ImageItem {
                        symbol: format!("GIF_{}", i + 1),
                        name: format!("Image {}", i + 1),
                        url: format!("{PICSUM_BASE_URL}/seed/{seed}/{}/{}?blur={}", cfg.width, cfg.height, cfg.blur),
                        kind: "gif".to_string(),
                        mode: "gif".to_string(),
                        sector: None,
                        source: None,
                    }
                })
                .collect();
            format_results(&results, format, None, ImageKind::Gif)
        }
        _ => format!("❌ Mode inconnu: {mode}. Utilisez 'auto', 'logo', 'photo', 'real' ou 'gif'."),
    }
}

fn build_picsum_url(seed: &str, cfg: PicsumConfig) -> String {
    let mut url = format!("{PICSUM_BASE_URL}/seed/{seed}/{}/{}", cfg.width, cfg.height);
    let mut params = Vec::new();
    if cfg.grayscale {
        params.push("grayscale".to_string());
    }
    if let Some(b) = cfg.blur {
        params.push(format!("blur={b}"));
    }
    if !params.is_empty() {
        url.push('?');
        url.push_str(&params.join("&"));
    }
    url
}

fn symbol_to_picsum(upper: &str) -> PicsumConfig {
    match upper {
        "ETH" | "SOL" | "TELEGRAM" => PicsumConfig { width: 800, height: 400, blur: None, grayscale: true },
        "USDT" => PicsumConfig { width: 800, height: 400, blur: Some(2), grayscale: false },
        "DOGE" | "DISCORD" => PicsumConfig { width: 800, height: 400, blur: Some(1), grayscale: false },
        "LINK" => PicsumConfig { width: 800, height: 600, blur: None, grayscale: false },
        _ => PicsumConfig { width: 800, height: 400, blur: None, grayscale: false },
    }
}

fn category_to_picsum(category: &str) -> PicsumConfig {
    match category {
        "crypto" | "dev" => PicsumConfig { width: 800, height: 400, blur: None, grayscale: true },
        "companies" => PicsumConfig { width: 800, height: 600, blur: None, grayscale: false },
        "ai" => PicsumConfig { width: 800, height: 400, blur: Some(2), grayscale: false },
        _ => PicsumConfig { width: 800, height: 400, blur: None, grayscale: false },
    }
}

fn symbol_to_gif(upper: &str) -> GifConfig {
    match upper {
        "BTC" | "SOL" | "SHIB" => GifConfig { width: 600, height: 300, blur: 3 },
        "USDT" | "USDC" | "AAPL" | "MSFT" => GifConfig { width: 600, height: 300, blur: 1 },
        _ => GifConfig { width: 600, height: 300, blur: 2 },
    }
}

fn category_to_gif(category: &str) -> GifConfig {
    match category {
        "companies" => GifConfig { width: 600, height: 300, blur: 1 },
        "gaming" => GifConfig { width: 600, height: 300, blur: 3 },
        _ => GifConfig { width: 600, height: 300, blur: 2 },
    }
}

fn matches_search(search_lower: &str, key: &str, name: &str, extra: Option<&str>) -> bool {
    if search_lower.is_empty() {
        return true;
    }
    key.to_lowercase().contains(search_lower)
        || name.to_lowercase().contains(search_lower)
        || extra.is_some_and(|e| e.to_lowercase().contains(search_lower))
}

fn push_logos(
    out: &mut Vec<ImageItem>,
    entries: &[LogoEntry],
    search_lower: &str,
    target_category: Option<&str>,
    kind: &str,
    mode: &str,
) {
    for entry in entries {
        if let Some(cat) = target_category
            && entry.category.as_deref() != Some(cat)
        {
            continue;
        }
        if !matches_search(search_lower, &entry.key, &entry.name, None) {
            continue;
        }
        out.push(ImageItem {
            symbol: entry.key.clone(),
            name: entry.name.clone(),
            url: entry.logo.clone(),
            kind: kind.to_string(),
            mode: mode.to_string(),
            sector: None,
            source: None,
        });
    }
}

fn push_real_images(
    out: &mut Vec<ImageItem>,
    entries: &[RealImageEntry],
    search_lower: &str,
    kind: &str,
    match_extra: fn(&RealImageEntry) -> Option<&str>,
) {
    for entry in entries {
        if !matches_search(search_lower, &entry.key, &entry.name, match_extra(entry)) {
            continue;
        }
        out.push(ImageItem {
            symbol: entry.key.clone(),
            name: entry.name.clone(),
            url: entry.image.clone(),
            kind: kind.to_string(),
            mode: "photo".to_string(),
            sector: None,
            source: Some("Unsplash".to_string()),
        });
    }
}

fn get_all_images(
    category: &str,
    sector: &str,
    subcategory: &str,
    search: &str,
    limit: usize,
    mode: &str,
) -> Vec<ImageItem> {
    let logos = logos_catalog();
    let real = real_images_catalog();
    let search_lower = search.to_lowercase();
    let mut results = Vec::new();

    if category == "all" || category == "crypto" {
        let allowed: Option<&[&str]> = if subcategory == "all" {
            None
        } else {
            Some(match subcategory {
                "top20" => &[
                    "BTC", "ETH", "XRP", "USDT", "BNB", "SOL", "USDC", "ADA", "DOGE", "TRX", "TON",
                    "LINK", "MATIC", "DOT", "SHIB", "AVAX", "LTC", "BCH", "UNI", "ATOM",
                ],
                "defi" => &["UNI", "AAVE", "MKR", "COMP", "SNX", "CRV", "SUSHI", "YFI", "INCH", "LDO", "RPL"],
                "meme" => &["DOGE", "SHIB", "PEPE", "FLOKI", "BONK"],
                "stablecoins" => &["USDT", "USDC", "DAI", "BUSD", "TUSD", "FRAX"],
                "exchanges" => &["BNB", "CRO", "OKB", "LEO"],
                "ai" => &["RNDR", "GRT"],
                _ => &[],
            })
        };
        for entry in &logos.crypto {
            if let Some(list) = allowed
                && !list.contains(&entry.key.as_str())
            {
                continue;
            }
            if !matches_search(&search_lower, &entry.key, &entry.name, None) {
                continue;
            }
            results.push(ImageItem {
                symbol: entry.key.clone(),
                name: entry.name.clone(),
                url: entry.logo.clone(),
                kind: "crypto".to_string(),
                mode: mode.to_string(),
                sector: None,
                source: None,
            });
        }
    }

    if category == "all" || category == "companies" {
        let target_sector = if sector == "all" {
            None
        } else {
            Some(match sector {
                "technology" => "Technology",
                "finance" => "Finance",
                "healthcare" => "Healthcare",
                "consumer" => "Consumer",
                "energy" => "Energy",
                "automotive" => "Automotive",
                "aerospace" => "Aerospace",
                "telecom" => "Telecom",
                "retail" => "Retail",
                "entertainment" => "Entertainment",
                _ => "",
            })
        };
        for entry in &logos.companies {
            if let Some(sec) = target_sector
                && entry.sector.as_deref() != Some(sec)
            {
                continue;
            }
            if !matches_search(&search_lower, &entry.key, &entry.name, None) {
                continue;
            }
            results.push(ImageItem {
                symbol: entry.key.clone(),
                name: entry.name.clone(),
                url: entry.logo.clone(),
                kind: "company".to_string(),
                mode: mode.to_string(),
                sector: entry.sector.clone(),
                source: None,
            });
        }
    }

    if category == "all" || category == "services" {
        let target_cat = if subcategory == "all" {
            None
        } else {
            Some(match subcategory {
                "social" => "Social",
                "cloud" => "Cloud",
                "exchange" => "Exchange",
                "broker" => "Broker",
                "index" => "Index",
                "bank" => "Bank",
                "payment" => "Payment",
                "news" => "News",
                "ai" => "AI",
                "dev" => "Dev",
                _ => "",
            })
        };
        for entry in &logos.misc {
            if let Some(cat) = target_cat
                && entry.category.as_deref() != Some(cat)
            {
                continue;
            }
            if !matches_search(&search_lower, &entry.key, &entry.name, None) {
                continue;
            }
            results.push(ImageItem {
                symbol: entry.key.clone(),
                name: entry.name.clone(),
                url: entry.logo.clone(),
                kind: entry.category.as_deref().unwrap_or_default().to_lowercase(),
                mode: mode.to_string(),
                sector: None,
                source: None,
            });
        }
    }

    if category == "all" || category == "pokemon" {
        let target = match subcategory {
            "type" => Some("Type"),
            "pokemon" => Some("Pokemon"),
            "item" => Some("Item"),
            "service" => Some("Service"),
            _ => None,
        };
        push_logos(&mut results, &logos.pokemon, &search_lower, target, "pokemon", mode);
    }

    if category == "all" || category == "anime" {
        let target = match subcategory {
            "service" => Some("Service"),
            "streaming" => Some("Streaming"),
            "studio" => Some("Studio"),
            "genre" => Some("Genre"),
            _ => None,
        };
        push_logos(&mut results, &logos.anime, &search_lower, target, "anime", mode);
    }

    if category == "all" || category == "steam" {
        let target = match subcategory {
            "platform" => Some("Platform"),
            "game" => Some("Game"),
            "hardware" => Some("Hardware"),
            "company" => Some("Company"),
            "event" => Some("Event"),
            "feature" => Some("Feature"),
            _ => None,
        };
        push_logos(&mut results, &logos.steam, &search_lower, target, "steam", mode);
    }

    if category == "all" || category == "devops" {
        let target = match subcategory {
            "cloud" => Some("Cloud"),
            "container" => Some("Container"),
            "iac" => Some("IaC"),
            "cicd" => Some("CI/CD"),
            "monitoring" => Some("Monitoring"),
            "logging" => Some("Logging"),
            _ => None,
        };
        push_logos(&mut results, &logos.devops, &search_lower, target, "devops", mode);
    }

    if category == "all" || category == "esport" {
        let target = match subcategory {
            "organizer" => Some("Organizer"),
            "platform" => Some("Platform"),
            "game" => Some("Game"),
            "team" => Some("Team"),
            "streaming" => Some("Streaming"),
            _ => None,
        };
        push_logos(&mut results, &logos.esport, &search_lower, target, "esport", mode);
    }

    if category == "all" || category == "videogame" {
        push_logos(&mut results, &logos.videogame, &search_lower, None, "videogame", mode);
    }
    if category == "all" || category == "party" {
        push_logos(&mut results, &logos.party, &search_lower, None, "party", mode);
    }
    if category == "all" || category == "simpleicons" {
        push_logos(&mut results, &logos.simpleicons, &search_lower, None, "simpleicons", mode);
    }
    if category == "all" || category == "themes" {
        push_logos(&mut results, &logos.themes, &search_lower, None, "theme", mode);
    }

    // Collections Unsplash dans l'ordre exact de listImages.ts.
    let by_cat: fn(&RealImageEntry) -> Option<&str> = |e| e.category.as_deref();
    let by_anime: fn(&RealImageEntry) -> Option<&str> = |e| e.anime.as_deref();
    let no_extra: fn(&RealImageEntry) -> Option<&str> = |_| None;

    type RealCollection<'a> = (&'a str, &'a [RealImageEntry], &'a str, fn(&RealImageEntry) -> Option<&str>);
    let real_collections: &[RealCollection<'_>] = &[
        ("anime_images", &real.anime_images, "anime_image", by_anime),
        ("cyberpunk", &real.cyberpunk, "cyberpunk_image", by_cat),
        ("devops_images", &real.devops_images, "devops_image", by_cat),
        ("nature", &real.nature, "nature_image", no_extra),
        ("esport_images", &real.esport_images, "esport_image", by_cat),
        ("abstract", &real.abstract_images, "abstract_image", by_cat),
        ("animals", &real.animals, "animal_image", by_cat),
        ("architecture", &real.architecture, "architecture_image", by_cat),
        ("art", &real.art, "art_image", by_cat),
        ("business", &real.business, "business_image", by_cat),
        ("fashion", &real.fashion, "fashion_image", by_cat),
        ("food", &real.food, "food_image", by_cat),
        ("neon", &real.neon, "neon_image", by_cat),
        ("night", &real.night, "night_image", by_cat),
        ("people", &real.people, "people_image", by_cat),
        ("space", &real.space, "space_image", by_cat),
        ("sports", &real.sports, "sport_image", by_cat),
        ("technology", &real.technology, "technology_image", by_cat),
        ("travel", &real.travel, "travel_image", by_cat),
        ("vintage", &real.vintage, "vintage_image", by_cat),
        ("wallpaper", &real.wallpaper, "wallpaper_image", by_cat),
        ("tech_ai", &real.tech_ai, "tech_ai_image", by_cat),
        ("development", &real.development, "development_image", by_cat),
        ("science", &real.science, "science_image", by_cat),
        ("finance_images", &real.finance_images, "finance_image", by_cat),
        ("gaming", &real.gaming, "gaming_image", by_cat),
        ("lifestyle", &real.lifestyle, "lifestyle_image", by_cat),
    ];

    for (cat_name, entries, kind, extra_fn) in real_collections {
        if category == "all" || category == *cat_name {
            push_real_images(&mut results, entries, &search_lower, kind, *extra_fn);
        }
    }

    if category == "real_images" {
        push_real_images(&mut results, &real.real_images, &search_lower, "real_image", no_extra);
    }

    results.truncate(limit);
    results
}

fn format_results(results: &[ImageItem], format: &str, single_symbol: Option<&str>, kind: ImageKind) -> String {
    if single_symbol.is_some() && results.len() == 1 {
        return results[0].url.clone();
    }

    match format {
        "urls" => results.iter().map(|r| r.url.as_str()).collect::<Vec<_>>().join("\n"),
        "compact" | "discord" => results
            .iter()
            .map(|r| format!("{}: {}", r.symbol, r.url))
            .collect::<Vec<_>>()
            .join("\n"),
        "json" => serde_json::to_string_pretty(results).unwrap_or_else(|_| "[]".to_string()),
        _ => {
            let lines: Vec<String> = results
                .iter()
                .map(|r| {
                    let sector = r.sector.as_deref().map(|s| format!(" ({s})")).unwrap_or_default();
                    format!("• **{}** - {}{sector}\n  {}", r.symbol, r.name, r.url)
                })
                .collect();
            let type_label = match kind {
                ImageKind::Photo => "photo(s) immersive(s)",
                ImageKind::Gif => "GIF(s) animé(s)",
                ImageKind::Logo => "logo(s)",
            };
            format!("🖼️ **{} {type_label} trouvé(s):**\n\n{}", results.len(), lines.join("\n\n"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn single_symbol_retourne_url_seule() {
        let out = list_images(&json!({ "symbols": "btc", "format": "discord" })).unwrap();
        assert_eq!(out, "https://assets.coingecko.com/coins/images/1/small/bitcoin.png");
    }

    #[test]
    fn multi_symbols_formats() {
        let out = list_images(&json!({ "symbols": ["BTC", "AAPL"], "format": "compact" })).unwrap();
        assert!(out.starts_with("BTC: https://assets.coingecko.com/"));
        assert!(out.contains("\nAAPL: https://cdn.simpleicons.org/apple/256.png"));

        let list = list_images(&json!({ "symbols": ["BTC", "AAPL"], "format": "list" })).unwrap();
        assert!(list.starts_with("🖼️ **2 logo(s) trouvé(s):**\n\n• **BTC** - Bitcoin"));
    }

    #[test]
    fn mode_auto_cyberpunk_et_warning_photo() {
        let out = list_images(&json!({ "category": "cyberpunk", "limit": 2, "format": "json" })).unwrap();
        let parsed: Value = serde_json::from_str(&out).unwrap();
        let arr = parsed.as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["type"], "cyberpunk_image");
        assert_eq!(arr[0]["source"], "Unsplash");

        let warn = list_images(&json!({ "category": "anime_images", "mode": "photo" })).unwrap();
        assert!(warn.contains("catégorie \"anime images\""));
    }

    #[test]
    fn mode_photo_et_gif_picsum() {
        let photo = list_images_with_seed(&json!({ "symbols": "eth", "mode": "photo" }), 1700000000000);
        assert_eq!(photo, "https://picsum.photos/seed/ETH1700000000000/800/400?grayscale");

        let gif = list_images_with_seed(&json!({ "symbols": "btc", "mode": "gif" }), 1700000000000);
        assert_eq!(gif, "https://picsum.photos/seed/BTC_gif_1700000000000/600/300?blur=3");
    }

    #[test]
    fn filtres_crypto_et_companies() {
        let out = list_images(&json!({
            "category": "crypto",
            "subcategory": "meme",
            "format": "urls"
        }))
        .unwrap();
        assert_eq!(out.lines().count(), 5);

        let comp = list_images(&json!({
            "category": "companies",
            "sector": "automotive",
            "format": "list",
            "limit": 2
        }))
        .unwrap();
        assert!(comp.contains("(Automotive)"));
    }
}

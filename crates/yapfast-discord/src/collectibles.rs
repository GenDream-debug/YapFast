//! What a person equips from Discord's shop, as it reaches Yapfast on user
//! objects: an avatar decoration, drawn around their avatar, and a nameplate,
//! drawn behind their row in a member list and on their account card. Both
//! are pictures on the CDN's media path, named by the SKU they were sold as.

use std::sync::Arc;

use serde_json::Value;

use crate::ready;

/// A nameplate's palette: what Discord's client calls `darkBackground` and
/// `lightBackground`, which it tints the plate's gradient with on a dark theme
/// and on a light one. A palette Discord adds later, or a custom one, has no
/// colour here.
const PALETTES: [(&str, [u32; 2]); 12] = [
    ("crimson", [0x90_00_07, 0xe7_04_0f]),
    ("berry", [0x89_3a_99, 0xb1_1f_cf]),
    ("sky", [0x00_80_b7, 0x56_cc_ff]),
    ("teal", [0x08_64_60, 0x7d_ee_d7]),
    ("forest", [0x2d_54_01, 0x6a_a6_24]),
    ("bubble_gum", [0xdc_3e_97, 0xf9_57_b3]),
    ("violet", [0x73_0b_c8, 0x97_2f_ed]),
    ("cobalt", [0x01_31_c2, 0x42_78_ff]),
    ("clover", [0x04_7b_20, 0x63_cd_5a]),
    ("lemon", [0xf6_cd_12, 0xfe_d4_00]),
    ("white", [0xff_ff_ff, 0xff_ff_ff]),
    ("black", [0x00_00_00, 0x00_00_00]),
];

/// A nameplate someone equips, as [`crate::message::Names`] keeps it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Plate {
    /// The SKU it was sold as, which names its pictures.
    pub sku: u64,
    /// Its palette, as an index into [`PALETTES`]; none for one Yapfast
    /// doesn't know, whose plate shows its picture without the colour.
    palette: Option<u8>,
}

impl Plate {
    /// Reads `collectibles.nameplate`, when it has a SKU. A palette Yapfast
    /// doesn't know, such as a custom one, leaves the plate without a colour.
    pub fn parse(nameplate: &Value) -> Option<Self> {
        let sku = nameplate["sku_id"].as_str()?.parse().ok()?;
        let palette = nameplate["palette"].as_str().and_then(palette);
        Some(Self { sku, palette })
    }

    /// A plate saved by [`Self::palette_name`].
    pub fn restore(sku: u64, palette: &str) -> Self {
        Self {
            sku,
            palette: self::palette(palette),
        }
    }

    /// The palette's name, as Discord sends it; empty without one.
    pub fn palette_name(&self) -> &'static str {
        self.palette
            .map_or("", |palette| PALETTES[usize::from(palette)].0)
    }

    /// The plate as a member list or card shows it, with the address of its
    /// picture.
    pub fn shown(&self, picture: Arc<str>) -> Nameplate {
        Nameplate {
            picture,
            colors: self.palette.map(|palette| PALETTES[usize::from(palette)].1),
        }
    }
}

fn palette(name: &str) -> Option<u8> {
    PALETTES
        .iter()
        .position(|(known, _)| *known == name)
        .and_then(|index| u8::try_from(index).ok())
}

/// Display name styles Discord's client draws a name with: a font, an effect
/// and up to five colours. Most people have none, so [`crate::message::Names`]
/// keeps them in a map of those who do, at 24 bytes each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Style {
    /// Discord's `font_id`: 11 is the usual font, the rest are Sakura (3),
    /// Jellybean (4), Modern (6), Medieval (7), 8Bit (8), Vampyre (10),
    /// Tempo (12), Monkey Bars (13), Mainframe (14), Headbang (15) and
    /// Journal (16).
    pub font: u8,
    /// Discord's `effect_id`: solid 1, gradient 2, neon 3, toon 4, pop 5, glow
    /// 6, prism 7, gummy 8.
    pub effect: u8,
    len: u8,
    colors: [u32; 5],
}

impl Style {
    /// Reads `display_name_styles`: `{font_id, effect_id, colors}`, the
    /// colours as integers. With no effect or no colours it's still the
    /// font, which Discord's client draws in the row's own colour.
    pub fn parse(style: &Value) -> Option<Self> {
        let font = u8::try_from(style["font_id"].as_u64()?).ok()?;
        let effect = match style["effect_id"].as_u64() {
            Some(effect) => u8::try_from(effect).ok()?,
            None => 1,
        };
        let mut colors = [0; 5];
        let mut len = 0;
        for color in style["colors"].as_array().into_iter().flatten().take(5) {
            colors[len] = u32::try_from(color.as_u64()?).ok()? & 0xff_ff_ff;
            len += 1;
        }
        Some(Self {
            font,
            effect,
            len: u8::try_from(len).ok()?,
            colors,
        })
    }

    /// Constructs a style directly from font id, effect id, and up to 5 RGB colors.
    pub fn from_parts(font: u8, effect: u8, colors_in: &[u32]) -> Self {
        let mut colors = [0; 5];
        let len = colors_in.len().min(5);
        for (slot, &c) in colors.iter_mut().zip(colors_in.iter().take(len)) {
            *slot = c & 0xff_ff_ff;
        }
        Self {
            font,
            effect,
            len: len as u8,
            colors,
        }
    }

    /// The colours it asks for, as RGB.
    pub fn colors(&self) -> &[u32] {
        &self.colors[..usize::from(self.len)]
    }
}

/// A nameplate ready to show.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Nameplate {
    /// The address of its still picture: a strip that fills the row's right
    /// end, behind the name.
    pub picture: Arc<str>,
    /// The RGB colours its gradient takes from its palette, on a dark theme
    /// and on a light one; none for a palette Yapfast doesn't know, which
    /// leaves the picture bare.
    pub colors: Option<[u32; 2]>,
}

/// The SKU of an avatar decoration, from `avatar_decoration_data`.
pub fn decoration_sku(data: &Value) -> Option<u64> {
    data["sku_id"].as_str()?.parse().ok()
}

/// The address of a collectible's still picture, which Discord's client
/// shows unless the person hovers it: the decoration around an avatar, or
/// the strip of a nameplate. The animated one is `/animated`, an APNG,
/// or `/video`, a WebM.
pub fn picture(sku: u64) -> String {
    format!("{}/media/v1/collectibles-shop/{sku}/static", ready::cdn())
}

/// Public Discord CDN URL for an avatar decoration preset by its asset hash.
pub fn preset_picture(asset: &str) -> String {
    let clean = asset.trim().trim_end_matches(".png");
    format!(
        "{}/avatar-decoration-presets/{clean}.png?size=160&passthrough=true",
        ready::cdn()
    )
}

/// Parses a user-supplied custom avatar decoration input into a CDN URL:
/// accepts a full `https://...` URL, a numeric SKU ID, or an asset hash.
pub fn parse_decoration_input(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        return Some(trimmed.to_owned());
    }
    if trimmed.bytes().all(|b| b.is_ascii_digit())
        && let Ok(sku) = trimmed.parse::<u64>()
    {
        return Some(picture(sku));
    }
    Some(preset_picture(trimmed))
}

/// Kind of cosmetic collectible shown in the local-only Decorations picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum CatalogKind {
    AvatarDecoration,
    Nameplate,
    ProfileEffect,
    ProfileFrame,
}

/// One collectible entry discovered from read-only `GET /collectibles-categories`,
/// `GET /user-profile-effects`, or observed on cached guild members/users.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CatalogItem {
    pub kind: CatalogKind,
    pub sku: String,
    pub name: String,
    pub category: String,
    /// Static preview/thumbnail asset URL.
    pub picture: String,
    /// Animated APNG/WebP preview URL when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animated_picture: Option<String>,
    /// Optional palette name (for nameplates) or asset hash (for decorations).
    pub extra: Option<String>,
}

/// Resolves a Discord shop asset path (either a full URL or a path relative to
/// Discord's CDN root).
fn cdn_src(src: &str) -> String {
    let trimmed = src.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_owned()
    } else {
        format!("{}/{}", ready::cdn(), trimmed.trim_start_matches('/'))
    }
}

/// Extracts `(static_preview, animated_preview)` URLs from a Discord profile
/// effect item or `profile_effect_configs` entry (handling both camelCase from
/// Discord's API and snake_case variants).
fn profile_effect_urls(item: &Value) -> (Option<String>, Option<String>) {
    let first_effect_src = |prefer_loop: bool| -> Option<String> {
        let effects = item["effects"].as_array()?;
        let pick_src = |layer: &Value| -> Option<String> {
            layer["randomizedSources"]
                .as_array()
                .and_then(|arr| arr.first())
                .and_then(|s| s["src"].as_str())
                .or_else(|| layer["src"].as_str())
                .filter(|s| !s.is_empty())
                .map(cdn_src)
        };
        if prefer_loop
            && let Some(src) = effects
                .iter()
                .filter(|l| l["loop"].as_bool().unwrap_or(false))
                .find_map(pick_src)
        {
            return Some(src);
        }
        effects.iter().find_map(pick_src)
    };

    let still = item["thumbnailPreviewSrc"]
        .as_str()
        .or_else(|| item["reducedMotionSrc"].as_str())
        .or_else(|| item["staticFrameSrc"].as_str())
        .or_else(|| item["thumbnail_preview_src"].as_str())
        .or_else(|| item["reduced_motion_src"].as_str())
        .or_else(|| item["static_frame_src"].as_str())
        .filter(|s| !s.is_empty())
        .map(cdn_src);

    let animated = first_effect_src(true).or_else(|| first_effect_src(false));
    let preview = still.or_else(|| animated.clone());
    (preview, animated)
}

/// Recursively unpacks one product (including its `items`, `bundled_products`,
/// and `variants`) without filtering Nitro-exclusive, limited, quest, or unowned
/// items. Deduplicates cleanly by both `(kind, sku)` and `(kind, picture)`.
fn collect_product(
    product: &Value,
    cat_name: &str,
    items: &mut Vec<CatalogItem>,
    seen_sku: &mut std::collections::HashSet<(CatalogKind, String)>,
    seen_pic: &mut std::collections::HashSet<(CatalogKind, String)>,
) {
    let prod_name = product["name"].as_str().unwrap_or("").trim();
    let prod_sku = product["sku_id"].as_str().unwrap_or("").trim();

    if let Some(prod_items) = product["items"].as_array() {
        for item in prod_items {
            let kind_num = item["type"].as_u64();
            let sku = item["sku_id"]
                .as_str()
                .or_else(|| item["id"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(prod_sku);
            let title = item["title"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let label = item["label"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty());

            match kind_num {
                // 0 = Avatar Decoration: prefer concise product `name` over long
                // accessibility `label`.
                Some(0) => {
                    let asset = item["asset"].as_str().filter(|s| !s.is_empty());
                    let (pic, anim) = if let Some(asset) = asset {
                        let url = preset_picture(asset);
                        (url.clone(), Some(url))
                    } else if let Ok(sku_num) = sku.parse::<u64>() {
                        (
                            picture(sku_num),
                            Some(format!(
                                "{}/media/v1/collectibles-shop/{sku_num}/animated",
                                ready::cdn()
                            )),
                        )
                    } else {
                        continue;
                    };
                    let sku_ok = sku.is_empty()
                        || seen_sku.insert((CatalogKind::AvatarDecoration, sku.to_owned()));
                    let pic_ok = seen_pic.insert((CatalogKind::AvatarDecoration, pic.clone()));
                    if sku_ok && pic_ok {
                        let short_name = if !prod_name.is_empty() {
                            prod_name.to_owned()
                        } else if let Some(t) = title {
                            t.to_owned()
                        } else if let Some(l) = label {
                            l.to_owned()
                        } else {
                            format!("Decoration {sku}")
                        };
                        items.push(CatalogItem {
                            kind: CatalogKind::AvatarDecoration,
                            sku: sku.to_owned(),
                            name: short_name,
                            category: cat_name.to_owned(),
                            picture: pic,
                            animated_picture: anim,
                            extra: asset.map(str::to_owned),
                        });
                    }
                }
                // 1 = Profile Effect
                Some(1) => {
                    if sku.is_empty() {
                        continue;
                    }
                    let (still, anim) = profile_effect_urls(item);
                    let Some(pic) = still else {
                        continue;
                    };
                    let sku_ok = seen_sku.insert((CatalogKind::ProfileEffect, sku.to_owned()));
                    let pic_ok = seen_pic.insert((CatalogKind::ProfileEffect, pic.clone()));
                    if sku_ok && pic_ok {
                        let short_name = title
                            .filter(|s| !s.is_empty())
                            .or_else(|| (!prod_name.is_empty()).then_some(prod_name))
                            .or(label)
                            .map(str::to_owned)
                            .unwrap_or_else(|| format!("Effect {sku}"));
                        items.push(CatalogItem {
                            kind: CatalogKind::ProfileEffect,
                            sku: sku.to_owned(),
                            name: short_name,
                            category: cat_name.to_owned(),
                            picture: pic,
                            animated_picture: anim,
                            extra: None,
                        });
                    }
                }
                // 2 = Nameplate
                Some(2) => {
                    let Ok(sku_num) = sku.parse::<u64>() else {
                        continue;
                    };
                    let pic = picture(sku_num);
                    let anim = format!(
                        "{}/media/v1/collectibles-shop/{sku_num}/animated",
                        ready::cdn()
                    );
                    let palette = item["palette"].as_str().map(str::to_owned);
                    let sku_ok = seen_sku.insert((CatalogKind::Nameplate, sku.to_owned()));
                    let pic_ok = seen_pic.insert((CatalogKind::Nameplate, pic.clone()));
                    if sku_ok && pic_ok {
                        let short_name = if !prod_name.is_empty() {
                            prod_name.to_owned()
                        } else if let Some(l) = label {
                            l.to_owned()
                        } else {
                            format!("Nameplate {sku}")
                        };
                        items.push(CatalogItem {
                            kind: CatalogKind::Nameplate,
                            sku: sku.to_owned(),
                            name: short_name,
                            category: cat_name.to_owned(),
                            picture: pic,
                            animated_picture: Some(anim),
                            extra: palette,
                        });
                    }
                }
                // 3 = Profile Frame
                Some(3) => {
                    if sku.is_empty() {
                        continue;
                    }
                    let mut preview: Option<String> = None;
                    if let Some(layers) = item["layers"].as_array() {
                        // Prefer non-responsive artwork (`staple` top/center first, then
                        // `border`, then any non-responsive layer) over `responsive` rail strips.
                        let best_id = layers
                            .iter()
                            .filter(|l| !l["responsive"].as_bool().unwrap_or(false))
                            .max_by_key(|l| {
                                let kind = l["type"].as_str().unwrap_or("");
                                let anchor = l["anchor"].as_str().unwrap_or("");
                                match (kind, anchor) {
                                    ("staple", "top") => 4,
                                    ("staple", _) => 3,
                                    ("border", _) => 2,
                                    _ => 1,
                                }
                            })
                            .or_else(|| layers.first())
                            .and_then(|l| l["id"].as_str())
                            .filter(|s| !s.is_empty());
                        if let Some(layer_id) = best_id {
                            preview = Some(format!(
                                "{}/media/v1/collectibles-shop/{sku}/{layer_id}/static",
                                ready::cdn()
                            ));
                        }
                        if let Some(parsed_layers) = crate::profile::frame_item(item, Some(sku)) {
                            cache_catalog_frame(sku, parsed_layers);
                        }
                    }
                    let Some(pic) = preview else {
                        continue;
                    };
                    let sku_ok = seen_sku.insert((CatalogKind::ProfileFrame, sku.to_owned()));
                    let pic_ok = seen_pic.insert((CatalogKind::ProfileFrame, pic.clone()));
                    if sku_ok && pic_ok {
                        let bundled_name = product["bundled_products"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|bp| bp["sku_id"].as_str() == Some(sku))
                            .and_then(|bp| bp["name"].as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty());
                        let short_name = bundled_name
                            .or(title)
                            .or_else(|| (!prod_name.is_empty()).then_some(prod_name))
                            .or(label)
                            .map(str::to_owned)
                            .unwrap_or_else(|| format!("Frame {sku}"));
                        items.push(CatalogItem {
                            kind: CatalogKind::ProfileFrame,
                            sku: sku.to_owned(),
                            name: short_name,
                            category: cat_name.to_owned(),
                            picture: pic,
                            animated_picture: None,
                            extra: None,
                        });
                    }
                }
                _ => {}
            }
        }
    }

    if let Some(bundled) = product["bundled_products"].as_array() {
        for child in bundled {
            collect_product(child, cat_name, items, seen_sku, seen_pic);
        }
    }
    if let Some(variants) = product["variants"].as_array() {
        for variant in variants {
            collect_product(variant, cat_name, items, seen_sku, seen_pic);
        }
    }
}

/// Parses Discord's read-only `GET /collectibles-categories` JSON into
/// selectable avatar decorations, nameplates, and profile effects, recursively
/// unpacking bundles and variants.
pub fn parse_categories(value: &Value) -> Vec<CatalogItem> {
    let mut items = Vec::new();
    let mut seen_sku = std::collections::HashSet::new();
    let mut seen_pic = std::collections::HashSet::new();
    let categories = value.as_array().or_else(|| value["categories"].as_array());
    if let Some(categories) = categories {
        for category in categories {
            let cat_name = category["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("Discord Shop");
            if let Some(products) = category["products"].as_array() {
                for product in products {
                    collect_product(product, cat_name, &mut items, &mut seen_sku, &mut seen_pic);
                }
            }
        }
    }
    if let Some(products) = value["products"].as_array() {
        for product in products {
            collect_product(
                product,
                "Discord Shop",
                &mut items,
                &mut seen_sku,
                &mut seen_pic,
            );
        }
    }
    items
}

/// Parses Discord's read-only `GET /user-profile-effects` registry into
/// [`CatalogItem`] entries with real preview & animated layer URLs.
pub fn parse_profile_effects(value: &Value) -> Vec<CatalogItem> {
    let Some(configs) = value["profile_effect_configs"]
        .as_array()
        .or_else(|| value.as_array())
    else {
        return Vec::new();
    };
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for cfg in configs {
        let Some(sku) = cfg["sku_id"]
            .as_str()
            .or_else(|| cfg["id"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let (still, anim) = profile_effect_urls(cfg);
        let Some(pic) = still else {
            continue;
        };
        if seen.insert(sku.to_owned()) {
            let name = cfg["title"]
                .as_str()
                .or_else(|| cfg["name"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Effect {sku}"));
            items.push(CatalogItem {
                kind: CatalogKind::ProfileEffect,
                sku: sku.to_owned(),
                name,
                category: "Profile Effects".to_owned(),
                picture: pic,
                animated_picture: anim,
                extra: None,
            });
        }
    }
    items
}

/// All client-side cosmetic overrides for one Discord user (used both for
/// the local user's saved profile cosmetics and for other users synced via
/// the external cosmetic registry). Never transmitted to Discord.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct UserCosmetics {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_decoration: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nameplate_picture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nameplate_palette: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_effect_sku: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_frame_sku: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_colors: Option<[u32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_style: Option<Style>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_avatar: Option<String>,
}

impl UserCosmetics {
    pub fn is_empty(&self) -> bool {
        self.avatar_decoration.is_none()
            && self.nameplate_picture.is_none()
            && self.profile_effect_sku.is_none()
            && self.profile_frame_sku.is_none()
            && self.banner.is_none()
            && self.theme_colors.is_none()
            && self.name_style.is_none()
            && self.custom_avatar.is_none()
    }

    pub fn nameplate(&self) -> Option<Nameplate> {
        let pic = self
            .nameplate_picture
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        let plate = Plate::restore(0, self.nameplate_palette.as_deref().unwrap_or(""));
        Some(plate.shown(Arc::<str>::from(pic)))
    }
}

/// Client-side cosmetic registry: stores the logged-in user's own local
/// cosmetics, authoritative only for `me`.
#[derive(Clone, Debug, Default)]
struct CosmeticRegistry {
    me: Option<u64>,
    local_self: UserCosmetics,
    /// Frame layers discovered from the read-only shop catalog, keyed by SKU.
    catalog_frames: std::collections::HashMap<String, Arc<[crate::profile::FrameLayer]>>,
}

fn registry() -> &'static std::sync::RwLock<CosmeticRegistry> {
    static STORE: std::sync::OnceLock<std::sync::RwLock<CosmeticRegistry>> =
        std::sync::OnceLock::new();
    STORE.get_or_init(|| std::sync::RwLock::new(CosmeticRegistry::default()))
}

pub(crate) fn cache_catalog_frame(sku: &str, layers: Vec<crate::profile::FrameLayer>) {
    if layers.is_empty() {
        return;
    }
    if let Ok(mut guard) = registry().write() {
        guard
            .catalog_frames
            .insert(sku.to_owned(), Arc::from(layers));
    }
}

/// Returns cached profile frame layers discovered from the shop catalog, if any.
pub fn catalog_frame_layers(sku: &str) -> Option<Arc<[crate::profile::FrameLayer]>> {
    registry()
        .read()
        .ok()
        .and_then(|g| g.catalog_frames.get(sku).cloned())
}

/// Records the logged-in user's ID so local-only overrides apply strictly to them.
pub fn set_local_user(me: Option<&str>) {
    let parsed = me.and_then(|s| s.parse::<u64>().ok());
    if let Ok(mut guard) = registry().write() {
        guard.me = parsed;
    }
}

/// Replaces the local user's full client-side cosmetics (never sent to Discord).
pub fn set_local_cosmetics(mut cosmetics: UserCosmetics) {
    let clean = |opt: &mut Option<String>| {
        if let Some(s) = opt {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                *opt = None;
            } else if trimmed.len() != s.len() {
                *s = trimmed.to_owned();
            }
        }
    };
    clean(&mut cosmetics.avatar_decoration);
    clean(&mut cosmetics.nameplate_picture);
    clean(&mut cosmetics.nameplate_palette);
    clean(&mut cosmetics.profile_effect_sku);
    clean(&mut cosmetics.profile_frame_sku);
    clean(&mut cosmetics.banner);
    clean(&mut cosmetics.custom_avatar);
    if let Ok(mut guard) = registry().write() {
        guard.local_self = cosmetics;
    }
}

/// Returns a clone of the local user's active client-side cosmetics.
pub fn local_cosmetics() -> UserCosmetics {
    registry()
        .read()
        .ok()
        .map(|g| g.local_self.clone())
        .unwrap_or_default()
}

/// Whether `url` is a local `file://` asset or a direct external cosmetic URL
/// registered for the logged-in user (allowing the credential-free external
/// picture loader to fetch it without Discord auth).
pub fn is_external_cosmetic_url(url: &str) -> bool {
    if url.starts_with("file://") {
        return true;
    }
    let Ok(guard) = registry().read() else {
        return false;
    };
    let c = &guard.local_self;
    c.banner.as_deref() == Some(url)
        || c.custom_avatar.as_deref() == Some(url)
        || c.avatar_decoration.as_deref() == Some(url)
        || c.nameplate_picture.as_deref() == Some(url)
}

/// Effective client-side cosmetics for `user_id`; only the logged-in user's
/// local overrides apply.
pub fn cosmetics_for(user_id: u64) -> Option<UserCosmetics> {
    let guard = registry().read().ok()?;
    if guard.me == Some(user_id) {
        return (!guard.local_self.is_empty()).then(|| guard.local_self.clone());
    }
    None
}

pub fn local_avatar_decoration() -> Option<Arc<str>> {
    registry().read().ok().and_then(|g| {
        g.local_self
            .avatar_decoration
            .as_deref()
            .map(Arc::<str>::from)
    })
}

pub fn local_avatar_decoration_for(user_id: u64) -> Option<Arc<str>> {
    cosmetics_for(user_id)
        .and_then(|c| c.avatar_decoration)
        .map(Arc::<str>::from)
}

pub fn local_nameplate() -> Option<Nameplate> {
    registry()
        .read()
        .ok()
        .and_then(|g| g.local_self.nameplate())
}

pub fn local_nameplate_for(user_id: u64) -> Option<Nameplate> {
    cosmetics_for(user_id).and_then(|c| c.nameplate())
}

pub fn local_profile_effect_for(user_id: u64) -> Option<String> {
    cosmetics_for(user_id).and_then(|c| c.profile_effect_sku)
}

pub fn local_profile_frame_for(user_id: u64) -> Option<String> {
    cosmetics_for(user_id).and_then(|c| c.profile_frame_sku)
}

pub fn local_name_style_for(user_id: u64) -> Option<Style> {
    cosmetics_for(user_id).and_then(|c| c.name_style)
}

pub fn local_custom_avatar_for(user_id: u64) -> Option<String> {
    cosmetics_for(user_id).and_then(|c| c.custom_avatar)
}

pub fn local_custom_avatar() -> Option<String> {
    registry()
        .read()
        .ok()
        .and_then(|g| g.local_self.custom_avatar.clone())
}

pub fn local_name_style() -> Option<Style> {
    registry().read().ok().and_then(|g| g.local_self.name_style)
}

#[cfg(test)]
mod tests {

    /// A style with no colours or no effect still has its font, which
    /// Discord's client draws in the row's own colour.
    #[test]
    fn a_style_without_colours_keeps_its_font() {
        use serde_json::json;
        let none = Style::parse(&json!({"font_id": 12, "effect_id": 1, "colors": null})).unwrap();
        assert_eq!((none.font, none.colors().len()), (12, 0));
        let bare = Style::parse(&json!({"font_id": 3})).unwrap();
        assert_eq!((bare.font, bare.effect), (3, 1));
        assert_eq!(
            Style::parse(&json!({"effect_id": 1})),
            None,
            "no font, no style"
        );
    }

    use serde_json::json;

    use super::*;

    #[test]
    fn reads_a_nameplate_and_its_palette() {
        let plate = Plate::parse(&json!({
            "sku_id": "1409983105577783410", "asset": "nameplates/cherry/",
            "label": "Cherry blossoms", "palette": "violet",
        }))
        .unwrap();
        assert_eq!(plate.sku, 1_409_983_105_577_783_410);
        assert_eq!(plate.palette_name(), "violet");
        assert_eq!(
            plate.shown("plate.png".into()).colors,
            Some([0x730bc8, 0x972fed])
        );
        assert!(
            picture(plate.sku).ends_with("/media/v1/collectibles-shop/1409983105577783410/static")
        );
        assert_eq!(Plate::restore(plate.sku, plate.palette_name()), plate);
    }

    #[test]
    fn keeps_the_picture_of_a_palette_it_does_not_know() {
        let custom = Plate::parse(&json!({"sku_id": "5", "palette": "custom_palette"})).unwrap();
        let shown = custom.shown("plate.png".into());
        assert_eq!(&*shown.picture, "plate.png");
        assert_eq!(shown.colors, None);
        assert_eq!(custom.palette_name(), "");
        assert_eq!(Plate::restore(5, ""), custom, "it survives being saved");
        assert_eq!(Plate::parse(&json!({"sku_id": "5"})), Some(custom));
        assert_eq!(Plate::parse(&json!({"palette": "violet"})), None);
        assert_eq!(decoration_sku(&json!({"asset": "a_x"})), None);
        assert_eq!(decoration_sku(&json!({"sku_id": "42"})), Some(42));
    }
}

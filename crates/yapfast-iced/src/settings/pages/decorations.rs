//! Settings → Decorations (Local Only): strictly client-side Discord cosmetic
//! overrides (Avatar Decorations, Nameplates, Profile Effects, Profile Frames,
//! Custom Banner, and Animated Avatar). Never sends `PATCH /users/@me` or any
//! write request to Discord.

use std::path::PathBuf;

use iced::{
    Alignment, Border, Color, Element, Length, Point, Rectangle, Size, Task,
    widget::{Space, button, column, container, row, stack, text},
};
use yapfast_core::{
    application::Action,
    yapfast_discord::{
        collectibles::{self, CatalogItem, CatalogKind},
        cosmetic_assets,
    },
};

use crate::{
    app::Message,
    controls::{self, Kind, action},
    ctx::{Cx, Pref as Shown, Request},
    elide::elide,
    fonts::{BOLD, MEDIUM, SEMIBOLD},
    form,
    layout::Layout,
    looks,
    settings::{Event as SettingsEvent, Page, Settings},
    style::{faded, rounded},
    widgets::Pic,
};

const SEARCH_ID: &str = "decorations-search";
const CUSTOM_ID: &str = "decorations-custom";
const BANNER_URL_ID: &str = "decorations-banner-url";
const AVATAR_URL_ID: &str = "decorations-avatar-url";

/// Number of animated cards shown per catalog page to keep decoding & scrolling smooth.
pub const PAGE_SIZE: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    AvatarDecorations,
    Nameplates,
    ProfileEffects,
    ProfileFrames,
}

impl Tab {
    const ALL: [Self; 4] = [
        Self::AvatarDecorations,
        Self::Nameplates,
        Self::ProfileEffects,
        Self::ProfileFrames,
    ];

    fn kind(self) -> CatalogKind {
        match self {
            Self::AvatarDecorations => CatalogKind::AvatarDecoration,
            Self::Nameplates => CatalogKind::Nameplate,
            Self::ProfileEffects => CatalogKind::ProfileEffect,
            Self::ProfileFrames => CatalogKind::ProfileFrame,
        }
    }
}

/// UI state for Settings → Decorations (Local Only).
#[derive(Default)]
pub struct State {
    pub tab: Tab,
    pub search: String,
    pub page: usize,
    pub custom_input: String,
    pub custom_error: Option<String>,
    pub banner_url: String,
    pub avatar_url: String,
    pub media_error: Option<String>,
}

impl State {
    pub fn from_layout(layout: &Layout) -> Self {
        Self {
            banner_url: layout.local_decorations.banner.clone().unwrap_or_default(),
            avatar_url: layout
                .local_decorations
                .custom_avatar
                .clone()
                .unwrap_or_default(),
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug)]
pub enum Event {
    Tab(usize),
    Search(String),
    PrevPage,
    NextPage,
    CustomInput(String),
    ApplyCustom,
    SelectAvatarDecoration {
        picture: String,
        label: String,
    },
    SelectNameplate {
        picture: String,
        palette: Option<String>,
        label: String,
    },
    SelectProfileEffect {
        sku: String,
        label: String,
    },
    SelectProfileFrame {
        sku: String,
        label: String,
    },
    ClearAvatarDecoration,
    ClearNameplate,
    ClearProfileEffect,
    ClearProfileFrame,
    BannerUrlInput(String),
    ApplyBannerUrl,
    PickBannerFile,
    PickedBannerFile(PathBuf),
    ClearBanner,
    AvatarUrlInput(String),
    ApplyAvatarUrl,
    PickAvatarFile,
    PickedAvatarFile(PathBuf),
    ClearCustomAvatar,
    ResetAll,
    RefreshCatalog,
}

fn msg(event: Event) -> Message {
    crate::app::settings(SettingsEvent::Decorations(event))
}

fn apply_local(cx: &mut Cx<'_>) {
    let local = cx.layout.local_decorations.clone();
    cx.keep("local_decorations", local.clone());
    cx.dispatch(Action::SetLocalDecorations {
        cosmetics: Box::new(local.to_user_cosmetics()),
    });
    cx.request(Request::Changed(Shown::Roster));
    cx.touch();
}

fn valid_media_url(raw: &str) -> bool {
    raw.starts_with("https://") || raw.starts_with("http://") || raw.starts_with("file://")
}

/// The usable width inside a settings page at this window width, after the
/// settings margins, left navigation, and page gutters (the overlay scrollbar
/// takes no layout width).
fn page_width(window_width: f32) -> f32 {
    (window_width - (2.0 * 72.0 + 266.0 + 2.0 * 24.0)).clamp(288.0, 696.0)
}

/// A compact secondary action in the decorations card's clear row.
fn clear_action<'a>(
    theme: &crate::theme::Theme,
    label: &'a str,
    event: Option<Event>,
) -> (f32, Element<'a, Message>) {
    // A conservative text measurement: these labels are short ASCII words,
    // so this packs rows before iced has to clip a button or wrap its label.
    let estimate = label.chars().count() as f32 * 7.8 + 20.0;
    (
        estimate,
        action(theme, label, Kind::Plain, event.map(msg))
            .small()
            .into(),
    )
}

fn pack_buttons<'a, M: Clone + 'a>(
    buttons: Vec<(f32, Element<'a, M>)>,
    available: f32,
    spacing: f32,
) -> Vec<Element<'a, M>> {
    let mut rows = Vec::new();
    let mut line: Vec<Element<'a, M>> = Vec::new();
    let mut used = 0.0;
    for (width, button) in buttons {
        let extra = if line.is_empty() { 0.0 } else { spacing };
        if !line.is_empty() && used + extra + width > available {
            rows.push(row(line).spacing(spacing).align_y(Alignment::Center).into());
            line = Vec::new();
            used = 0.0;
        }
        used += if line.is_empty() {
            width
        } else {
            width + spacing
        };
        line.push(button);
    }
    if !line.is_empty() {
        rows.push(row(line).spacing(spacing).align_y(Alignment::Center).into());
    }
    rows
}

fn decorations_tabs<'a>(theme: &crate::theme::Theme, selected: usize) -> Element<'a, Message> {
    let labels = ["Avatars", "Nameplates", "Effects", "Frames"];
    let ground_colour = theme.sunken;
    let line_colour = faded(theme.line, 0.85);
    let mut line = row![].spacing(2).width(Length::Fill).height(28);
    for (index, label) in labels.into_iter().enumerate() {
        let is_selected = index == selected;
        let ground = if is_selected {
            theme.active
        } else {
            Color::TRANSPARENT
        };
        let hover = theme.hover;
        let ink = if is_selected { theme.text } else { theme.muted };
        let tab = button(
            container(
                text(label)
                    .size(11)
                    .font(if is_selected { SEMIBOLD } else { MEDIUM })
                    .color(ink)
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .height(28)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
        )
        .padding(0)
        .width(Length::FillPortion(1))
        .height(28)
        .on_press(msg(Event::Tab(index)))
        .style(move |_, status| button::Style {
            background: Some(
                if matches!(status, button::Status::Hovered) && !is_selected {
                    hover
                } else {
                    ground
                }
                .into(),
            ),
            border: Border {
                radius: 6.0.into(),
                ..Default::default()
            },
            text_color: ink,
            ..Default::default()
        });
        line = line.push(tab);
    }
    container(line)
        .padding(3)
        .width(Length::Fill)
        .height(34)
        .style(move |_| container::Style {
            background: Some(ground_colour.into()),
            border: Border {
                color: line_colour,
                width: 1.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        })
        .into()
}

fn short_source(url: &str) -> String {
    if let Some(path) = cosmetic_assets::url_to_file_path(url) {
        return path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| url.to_owned());
    }
    let clean = url.split(['?', '#']).next().unwrap_or(url);
    clean
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| url.to_owned())
}

impl Settings {
    pub(in crate::settings) fn decorations_event(
        &mut self,
        event: Event,
        cx: &mut Cx<'_>,
    ) -> Task<Message> {
        match event {
            Event::Tab(index) => {
                self.decorations.tab = Tab::ALL.get(index).copied().unwrap_or_default();
                self.decorations.page = 0;
                self.decorations.custom_error = None;
                cx.touch();
            }
            Event::Search(query) => {
                self.decorations.search = query;
                self.decorations.page = 0;
                cx.touch();
            }
            Event::PrevPage => {
                self.decorations.page = self.decorations.page.saturating_sub(1);
                cx.touch();
            }
            Event::NextPage => {
                let total = matching_count(&cx.state().collectibles_catalog, &self.decorations);
                let max_page = total.saturating_sub(1) / PAGE_SIZE;
                if self.decorations.page < max_page {
                    self.decorations.page += 1;
                    cx.touch();
                }
            }
            Event::CustomInput(text) => {
                self.decorations.custom_input = text;
                self.decorations.custom_error = None;
            }
            Event::ApplyCustom => {
                let raw = self.decorations.custom_input.trim().to_owned();
                if raw.is_empty() {
                    self.decorations.custom_error =
                        Some("Enter an asset hash, SKU ID, or CDN URL.".to_owned());
                    return Task::none();
                }
                match self.decorations.tab {
                    Tab::AvatarDecorations => {
                        let Some(url) = collectibles::parse_decoration_input(&raw) else {
                            self.decorations.custom_error =
                                Some("Could not parse decoration input.".to_owned());
                            return Task::none();
                        };
                        cx.layout.local_decorations.avatar_decoration = Some(url);
                        cx.layout.local_decorations.avatar_decoration_label =
                            Some(format!("Custom ({raw})"));
                        self.decorations.custom_error = None;
                        apply_local(cx);
                    }
                    Tab::Nameplates => {
                        let url = if raw.starts_with("https://") || raw.starts_with("http://") {
                            raw.clone()
                        } else if let Ok(sku) = raw.parse::<u64>() {
                            collectibles::picture(sku)
                        } else {
                            self.decorations.custom_error = Some(
                                "Enter a numeric nameplate SKU ID or full CDN URL.".to_owned(),
                            );
                            return Task::none();
                        };
                        cx.layout.local_decorations.nameplate_picture = Some(url);
                        cx.layout.local_decorations.nameplate_palette = None;
                        cx.layout.local_decorations.nameplate_label =
                            Some(format!("Custom ({raw})"));
                        self.decorations.custom_error = None;
                        apply_local(cx);
                    }
                    Tab::ProfileEffects => {
                        if !raw.bytes().all(|b| b.is_ascii_digit()) {
                            self.decorations.custom_error =
                                Some("Enter a numeric Profile Effect SKU ID.".to_owned());
                            return Task::none();
                        }
                        cx.layout.local_decorations.profile_effect_sku = Some(raw.clone());
                        cx.layout.local_decorations.profile_effect_label =
                            Some(format!("Custom Effect ({raw})"));
                        self.decorations.custom_error = None;
                        apply_local(cx);
                    }
                    Tab::ProfileFrames => {
                        if !raw.bytes().all(|b| b.is_ascii_digit()) {
                            self.decorations.custom_error =
                                Some("Enter a numeric Profile Frame SKU ID.".to_owned());
                            return Task::none();
                        }
                        cx.layout.local_decorations.profile_frame_sku = Some(raw.clone());
                        cx.layout.local_decorations.profile_frame_label =
                            Some(format!("Custom Frame ({raw})"));
                        self.decorations.custom_error = None;
                        apply_local(cx);
                    }
                }
            }
            Event::SelectAvatarDecoration { picture, label } => {
                cx.layout.local_decorations.avatar_decoration = Some(picture);
                cx.layout.local_decorations.avatar_decoration_label = Some(label);
                apply_local(cx);
            }
            Event::SelectNameplate {
                picture,
                palette,
                label,
            } => {
                cx.layout.local_decorations.nameplate_picture = Some(picture);
                cx.layout.local_decorations.nameplate_palette = palette;
                cx.layout.local_decorations.nameplate_label = Some(label);
                apply_local(cx);
            }
            Event::SelectProfileEffect { sku, label } => {
                cx.layout.local_decorations.profile_effect_sku = Some(sku);
                cx.layout.local_decorations.profile_effect_label = Some(label);
                apply_local(cx);
            }
            Event::SelectProfileFrame { sku, label } => {
                cx.layout.local_decorations.profile_frame_sku = Some(sku);
                cx.layout.local_decorations.profile_frame_label = Some(label);
                apply_local(cx);
            }
            Event::ClearAvatarDecoration => {
                cx.layout.local_decorations.avatar_decoration = None;
                cx.layout.local_decorations.avatar_decoration_label = None;
                apply_local(cx);
            }
            Event::ClearNameplate => {
                cx.layout.local_decorations.nameplate_picture = None;
                cx.layout.local_decorations.nameplate_palette = None;
                cx.layout.local_decorations.nameplate_label = None;
                apply_local(cx);
            }
            Event::ClearProfileEffect => {
                cx.layout.local_decorations.profile_effect_sku = None;
                cx.layout.local_decorations.profile_effect_label = None;
                apply_local(cx);
            }
            Event::ClearProfileFrame => {
                cx.layout.local_decorations.profile_frame_sku = None;
                cx.layout.local_decorations.profile_frame_label = None;
                apply_local(cx);
            }
            Event::BannerUrlInput(text) => {
                self.decorations.banner_url = text;
                self.decorations.media_error = None;
            }
            Event::ApplyBannerUrl => {
                let raw = self.decorations.banner_url.trim().to_owned();
                if raw.is_empty() {
                    cx.layout.local_decorations.banner = None;
                    self.decorations.media_error = None;
                    apply_local(cx);
                } else if valid_media_url(&raw) {
                    cx.layout.local_decorations.banner = Some(raw);
                    self.decorations.media_error = None;
                    apply_local(cx);
                } else {
                    self.decorations.media_error = Some(
                        "Enter a valid https://, http://, or file:// image/GIF URL.".to_owned(),
                    );
                }
            }
            Event::PickBannerFile => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .set_title("Choose Local Profile Banner (PNG/JPG/GIF/WebP)")
                            .add_filter("Pictures", &["png", "jpg", "jpeg", "gif", "webp"])
                            .pick_file()
                            .await
                            .map(|file| file.path().to_owned())
                    },
                    |path| match path {
                        Some(path) => msg(Event::PickedBannerFile(path)),
                        None => Message::Nothing,
                    },
                );
            }
            Event::PickedBannerFile(path) => {
                let url = cosmetic_assets::file_path_to_url(&path);
                self.decorations.banner_url = url.clone();
                self.decorations.media_error = None;
                cx.layout.local_decorations.banner = Some(url);
                apply_local(cx);
            }
            Event::ClearBanner => {
                self.decorations.banner_url.clear();
                self.decorations.media_error = None;
                cx.layout.local_decorations.banner = None;
                apply_local(cx);
            }
            Event::AvatarUrlInput(text) => {
                self.decorations.avatar_url = text;
                self.decorations.media_error = None;
            }
            Event::ApplyAvatarUrl => {
                let raw = self.decorations.avatar_url.trim().to_owned();
                if raw.is_empty() {
                    cx.layout.local_decorations.custom_avatar = None;
                    self.decorations.media_error = None;
                    apply_local(cx);
                } else if valid_media_url(&raw) {
                    cx.layout.local_decorations.custom_avatar = Some(raw);
                    self.decorations.media_error = None;
                    apply_local(cx);
                } else {
                    self.decorations.media_error = Some(
                        "Enter a valid https://, http://, or file:// image/GIF URL.".to_owned(),
                    );
                }
            }
            Event::PickAvatarFile => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .set_title("Choose Local Animated/Custom Avatar (PNG/JPG/GIF/WebP)")
                            .add_filter("Pictures", &["png", "jpg", "jpeg", "gif", "webp"])
                            .pick_file()
                            .await
                            .map(|file| file.path().to_owned())
                    },
                    |path| match path {
                        Some(path) => msg(Event::PickedAvatarFile(path)),
                        None => Message::Nothing,
                    },
                );
            }
            Event::PickedAvatarFile(path) => {
                let url = cosmetic_assets::file_path_to_url(&path);
                self.decorations.avatar_url = url.clone();
                self.decorations.media_error = None;
                cx.layout.local_decorations.custom_avatar = Some(url);
                apply_local(cx);
            }
            Event::ClearCustomAvatar => {
                self.decorations.avatar_url.clear();
                self.decorations.media_error = None;
                cx.layout.local_decorations.custom_avatar = None;
                apply_local(cx);
            }
            Event::ResetAll => {
                cx.layout.local_decorations = Default::default();
                self.decorations.banner_url.clear();
                self.decorations.avatar_url.clear();
                self.decorations.custom_error = None;
                self.decorations.media_error = None;
                apply_local(cx);
            }
            Event::RefreshCatalog => {
                cx.dispatch(Action::LoadCollectiblesCatalog);
                cx.touch();
            }
        }
        Task::none()
    }
}

fn item_matches(item: &CatalogItem, state: &State) -> bool {
    if item.kind != state.tab.kind() {
        return false;
    }
    let needle = state.search.trim().to_lowercase();
    needle.is_empty()
        || item.name.to_lowercase().contains(&needle)
        || item.category.to_lowercase().contains(&needle)
        || item.sku.contains(&needle)
}

pub fn matching_count(catalog: &[CatalogItem], state: &State) -> usize {
    catalog.iter().filter(|i| item_matches(i, state)).count()
}

/// Returns the visible paginated slice of catalog items for the active tab & search.
pub fn visible_page_items<'a>(catalog: &'a [CatalogItem], state: &State) -> Vec<&'a CatalogItem> {
    let all: Vec<&CatalogItem> = catalog.iter().filter(|i| item_matches(i, state)).collect();
    let max_page = all.len().saturating_sub(1) / PAGE_SIZE;
    let page = state.page.min(max_page);
    let start = page * PAGE_SIZE;
    let end = (start + PAGE_SIZE).min(all.len());
    all[start..end].to_vec()
}

/// Resolves the `(still_url, animated_url)` pair for the currently equipped
/// local profile effect SKU, if present in the loaded catalog or fetched effects.
pub fn equipped_effect_urls<'a>(
    catalog: &'a [CatalogItem],
    fetched: &'a [std::sync::Arc<yapfast_core::chat::ProfileEffect>],
    sku: Option<&str>,
) -> Option<(Option<&'a str>, Option<&'a str>)> {
    let sku = sku?;
    if let Some(item) = catalog
        .iter()
        .find(|i| i.kind == CatalogKind::ProfileEffect && i.sku == sku)
    {
        return Some((
            Some(item.picture.as_str()),
            item.animated_picture.as_deref(),
        ));
    }
    if let Some(effect) = fetched.iter().find(|e| e.sku == sku) {
        let anim = effect
            .layers
            .iter()
            .find(|l| l.looped)
            .or_else(|| effect.layers.first())
            .map(|l| l.src.as_str());
        return Some((effect.still.as_deref(), anim));
    }
    None
}

/// Draws an animated picture (`cx.moving`) when decoded, falling back smoothly
/// to its static frame (`cx.picture`) while downloading or if static.
fn animated_or_still<'a>(
    cx: crate::ctx::Ctx<'a>,
    still: Option<&str>,
    animated: Option<&str>,
    width: f32,
    height: f32,
    cover: bool,
    radius: f32,
) -> Option<Element<'a, Message>> {
    let size = Size::new(width, height);
    let at = Rectangle::new(Point::ORIGIN, size);
    if let Some(anim_url) = animated
        && let Some(moving) = cx.moving(anim_url, size, at, cover)
    {
        return Some(moving.radius(radius).into());
    }
    if let Some(still_url) = still
        && let Some(moving) = cx.moving(still_url, size, at, cover)
    {
        return Some(moving.radius(radius).into());
    }
    if let Some(still_url) = still
        && let Some(handle) = cx.picture(still_url, width as u32, height as u32, cover)
    {
        return Some(Pic::new(handle, size).radius(radius).into());
    }
    if let Some(anim_url) = animated
        && let Some(handle) = cx.picture(anim_url, width as u32, height as u32, cover)
    {
        return Some(Pic::new(handle, size).radius(radius).into());
    }
    None
}

impl<'a> Page<'a> {
    pub(in crate::settings) fn decorations_page(self) -> Element<'a, Message> {
        let theme = self.cx.look.theme;
        let ui = &self.s.decorations;
        let local = &self.cx.layout.local_decorations;
        let app_state = self.cx.state;

        let active_name = app_state.account_name.as_deref().unwrap_or("You");
        let active_dec = app_state.account_decoration.as_deref();
        let active_plate = app_state.account_nameplate.as_ref();

        // Always animate the top live preview card continuously.
        let preview_avatar = self.cx.face(
            crate::pictures::Face::new(app_state.account_avatar.as_deref(), active_name, 64.0)
                .decoration(active_dec, true)
                .animate(true),
        );

        let dec_label = local
            .avatar_decoration_label
            .as_deref()
            .or_else(|| {
                local
                    .avatar_decoration
                    .as_deref()
                    .map(|_| "Custom Decoration")
            })
            .unwrap_or("Real Profile");
        let plate_label = local
            .nameplate_label
            .as_deref()
            .or_else(|| {
                local
                    .nameplate_picture
                    .as_deref()
                    .map(|_| "Custom Nameplate")
            })
            .unwrap_or("Real Profile");
        let effect_label = local
            .profile_effect_label
            .as_deref()
            .or_else(|| local.profile_effect_sku.as_deref())
            .unwrap_or("Real Profile");
        let frame_label = local
            .profile_frame_label
            .as_deref()
            .or_else(|| local.profile_frame_sku.as_deref())
            .unwrap_or("None");

        let has_any = local.avatar_decoration.is_some()
            || local.nameplate_picture.is_some()
            || local.profile_effect_sku.is_some()
            || local.profile_frame_sku.is_some()
            || local.banner.is_some()
            || local.theme_colors.is_some()
            || local.name_style.is_some()
            || local.custom_avatar.is_some();

        let preview_w = page_width(self.cx.look.window.width) - 24.0;

        let mut clear_btns: Vec<(f32, Element<'a, Message>)> = vec![clear_action(
            theme,
            "Reset All",
            has_any.then_some(Event::ResetAll),
        )];
        if local.avatar_decoration.is_some() {
            clear_btns.push(clear_action(
                theme,
                "Avatar",
                Some(Event::ClearAvatarDecoration),
            ));
        }
        if local.nameplate_picture.is_some() {
            clear_btns.push(clear_action(
                theme,
                "Nameplate",
                Some(Event::ClearNameplate),
            ));
        }
        if local.profile_effect_sku.is_some() {
            clear_btns.push(clear_action(
                theme,
                "Effect",
                Some(Event::ClearProfileEffect),
            ));
        }
        if local.profile_frame_sku.is_some() {
            clear_btns.push(clear_action(theme, "Frame", Some(Event::ClearProfileFrame)));
        }
        if local.banner.is_some() {
            clear_btns.push(clear_action(theme, "Banner", Some(Event::ClearBanner)));
        }
        if local.custom_avatar.is_some() {
            clear_btns.push(clear_action(
                theme,
                "Avatar Art",
                Some(Event::ClearCustomAvatar),
            ));
        }
        let clear_actions =
            column(pack_buttons(clear_btns, (preview_w - 6.0).max(240.0), 8.0)).spacing(6);

        // Layered visual banner: Custom Banner or Nameplate strip (animated) +
        // Profile Effect + Avatar & Decoration (animated), under one compact
        // horizontal scrim so the copy always stays readable.
        let banner_h = 128.0;
        let mut banner_layers = stack![
            container(Space::new().width(Length::Fill).height(banner_h))
                .width(Length::Fill)
                .height(banner_h)
                .style(move |_| rounded(theme.sunken, 8.0)),
        ];

        // Layer 1: Custom Banner (if set) or Active Nameplate strip behind user info.
        let bg_visual = if let Some(banner_url) = local.banner.as_deref() {
            animated_or_still(
                self.cx,
                Some(banner_url),
                Some(banner_url),
                preview_w,
                banner_h,
                true,
                8.0,
            )
        } else if let Some(plate) = active_plate {
            let plate_anim = looks::animated_url(&plate.picture);
            animated_or_still(
                self.cx,
                Some(&plate.picture),
                Some(&plate_anim),
                preview_w,
                banner_h,
                true,
                8.0,
            )
        } else {
            None
        };
        if let Some(bg_vis) = bg_visual {
            banner_layers = banner_layers.push(
                container(bg_vis)
                    .width(Length::Fill)
                    .height(banner_h)
                    .clip(true),
            );
        }

        // Layer 2: the profile effect spans the whole card, so its artwork
        // never ends in a vertical grey seam halfway across the banner.
        if let Some((still, anim)) = equipped_effect_urls(
            &app_state.collectibles_catalog,
            &app_state.profile_effects,
            local.profile_effect_sku.as_deref(),
        ) && let Some(effect_vis) =
            animated_or_still(self.cx, still, anim, preview_w, banner_h, true, 8.0)
        {
            banner_layers = banner_layers.push(
                container(effect_vis)
                    .width(Length::Fill)
                    .height(banner_h)
                    .clip(true),
            );
        }

        // Layer 3: a light overall scrim plus a left-to-right gradient, so the
        // avatar, name and metadata stay legible over any banner or effect.
        banner_layers = banner_layers.push(
            container(Space::new().width(Length::Fill).height(banner_h))
                .width(Length::Fill)
                .height(banner_h)
                .style(|_| rounded(Color::from_rgba(0.0, 0.0, 0.0, 0.22), 8.0)),
        );
        let gradient_part = |alpha: f32, portion: u16, radii: [f32; 4]| {
            container(Space::new().width(Length::Fill).height(banner_h))
                .width(Length::FillPortion(portion))
                .height(banner_h)
                .style(move |_| {
                    rounded(
                        Color::from_rgba(0.0, 0.0, 0.0, alpha),
                        crate::style::corners(radii),
                    )
                })
        };
        banner_layers = banner_layers.push(
            row![
                gradient_part(0.32, 5, [8.0, 0.0, 0.0, 8.0]),
                gradient_part(0.14, 3, [0.0; 4]),
                gradient_part(0.02, 2, [0.0, 8.0, 8.0, 0.0]),
            ]
            .width(Length::Fill)
            .height(banner_h),
        );

        // Layer 4: Avatar + Animated Avatar Decoration + active cosmetic summary.
        banner_layers = banner_layers.push(
            container(
                row![
                    container(preview_avatar).width(84).height(84).center(84),
                    container(
                        column![
                            elide(active_name.to_owned())
                                .size(16.0)
                                .font(BOLD)
                                .color(Color::WHITE),
                            elide(format!("Avatar: {dec_label} · Nameplate: {plate_label}"))
                                .size(12.0)
                                .color(Color::from_rgba(0.92, 0.93, 0.96, 0.94)),
                            elide(format!("Effect: {effect_label} · Frame: {frame_label}"))
                                .size(12.0)
                                .color(Color::from_rgba(0.92, 0.93, 0.96, 0.94)),
                            elide(format!(
                                "Banner: {} · Avatar Art: {}",
                                local
                                    .banner
                                    .as_deref()
                                    .map(short_source)
                                    .unwrap_or_else(|| "None".to_owned()),
                                local
                                    .custom_avatar
                                    .as_deref()
                                    .map(short_source)
                                    .unwrap_or_else(|| "None".to_owned()),
                            ))
                            .size(12.0)
                            .color(Color::from_rgba(0.84, 0.86, 0.90, 0.88)),
                        ]
                        .spacing(3)
                        .width(Length::Fill),
                    )
                    .width(Length::Fill)
                    .clip(true),
                ]
                .spacing(16)
                .align_y(Alignment::Center),
            )
            .padding([12, 16])
            .width(Length::Fill)
            .height(banner_h)
            .align_y(Alignment::Center),
        );

        let visual_banner: Element<'a, Message> = controls::edged(
            container(banner_layers)
                .width(Length::Fill)
                .height(banner_h)
                .clip(true),
            theme.line,
            8.0,
        );
        let equipped_frame_layers: Vec<yapfast_core::chat::ProfileFrameLayer> = local
            .profile_frame_sku
            .as_deref()
            .and_then(collectibles::catalog_frame_layers)
            .map(|layers| layers.iter().map(Into::into).collect())
            .filter(|layers: &Vec<_>| !layers.is_empty())
            .or_else(|| {
                local.profile_frame_sku.as_ref()?;
                app_state
                    .account_profile
                    .as_ref()
                    .filter(|own| !own.frame.is_empty())
                    .map(|own| own.frame.to_vec())
            })
            .unwrap_or_default();
        let visual_banner: Element<'a, Message> = if let Some(mini_frame) =
            crate::profile::cosmetic::frame_tile_layers(
                self.cx,
                &equipped_frame_layers,
                Size::new(104.0, banner_h),
            ) {
            row![
                container(visual_banner)
                    .width(Length::Fill)
                    .height(banner_h),
                controls::edged(
                    container(mini_frame)
                        .width(104.0)
                        .height(banner_h)
                        .style(move |_| rounded(theme.sunken, 8)),
                    theme.line,
                    8.0,
                ),
            ]
            .spacing(10)
            .width(Length::Fill)
            .align_y(Alignment::Center)
            .into()
        } else {
            visual_banner
        };

        let preview_card = container(
            column![visual_banner, clear_actions]
                .spacing(10)
                .width(Length::Fill),
        )
        .padding(12)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(theme.raised.into()),
            border: Border {
                color: theme.line,
                width: 1.0,
                radius: 10.0.into(),
            },
            ..Default::default()
        });

        // Custom Banner & Animated Avatar (Local Only) section.
        let mut media_group = column![
            form::heading(theme, "CUSTOM BANNER & ANIMATED AVATAR (LOCAL ONLY)"),
            form::note(
                theme,
                "Pick any local PNG/JPG/WebP/GIF file or paste a direct image URL. Never uploaded to Discord; also editable from Main Profile → Theme & Banner / Avatar.",
            ),
            text("Profile Banner").size(13).font(SEMIBOLD).color(theme.text),
            {
                let field = controls::field(
                    theme,
                    BANNER_URL_ID,
                    "Local file path (file://...) or direct image/GIF URL...",
                    &ui.banner_url,
                    false,
                    true,
                )
                .on_input(|v| msg(Event::BannerUrlInput(v)))
                .on_submit(msg(Event::ApplyBannerUrl));
                let choose = action(
                    theme,
                    "Choose",
                    Kind::Plain,
                    Some(msg(Event::PickBannerFile)),
                )
                .small();
                let apply = action(
                    theme,
                    "Apply",
                    Kind::Primary,
                    Some(msg(Event::ApplyBannerUrl)),
                )
                .small();
                let clear = action(
                    theme,
                    "Clear",
                    Kind::Plain,
                    local.banner.is_some().then_some(msg(Event::ClearBanner)),
                )
                .small();
                let controls: Element<'_, Message> = if self.cx.look.window.width < 900.0 {
                    column![
                        field.width(Length::Fill),
                        row![choose, apply, clear]
                            .spacing(6)
                            .align_y(Alignment::Center),
                    ]
                    .spacing(6)
                    .into()
                } else {
                    row![
                        field.width(Length::Fill),
                        choose,
                        apply,
                        clear,
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into()
                };
                controls
            },
            text("Animated / Custom Avatar Override")
                .size(13)
                .font(SEMIBOLD)
                .color(theme.text),
            {
                let field = controls::field(
                    theme,
                    AVATAR_URL_ID,
                    "Local GIF/WebP file or direct image URL...",
                    &ui.avatar_url,
                    false,
                    true,
                )
                .on_input(|v| msg(Event::AvatarUrlInput(v)))
                .on_submit(msg(Event::ApplyAvatarUrl));
                let choose = action(
                    theme,
                    "Choose",
                    Kind::Plain,
                    Some(msg(Event::PickAvatarFile)),
                )
                .small();
                let apply = action(
                    theme,
                    "Apply",
                    Kind::Primary,
                    Some(msg(Event::ApplyAvatarUrl)),
                )
                .small();
                let clear = action(
                    theme,
                    "Clear",
                    Kind::Plain,
                    local
                        .custom_avatar
                        .is_some()
                        .then_some(msg(Event::ClearCustomAvatar)),
                )
                .small();
                let controls: Element<'_, Message> = if self.cx.look.window.width < 900.0 {
                    column![
                        field.width(Length::Fill),
                        row![choose, apply, clear]
                            .spacing(6)
                            .align_y(Alignment::Center),
                    ]
                    .spacing(6)
                    .into()
                } else {
                    row![
                        field.width(Length::Fill),
                        choose,
                        apply,
                        clear,
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into()
                };
                controls
            },
        ]
        .spacing(8);
        if let Some(err) = &ui.media_error {
            media_group = media_group.push(form::error(theme, err.as_str()));
        }

        let tab_idx = Tab::ALL.iter().position(|&t| t == ui.tab).unwrap_or(0);
        let tab_counts = [
            app_state
                .collectibles_catalog
                .iter()
                .filter(|i| i.kind == CatalogKind::AvatarDecoration)
                .count(),
            app_state
                .collectibles_catalog
                .iter()
                .filter(|i| i.kind == CatalogKind::Nameplate)
                .count(),
            app_state
                .collectibles_catalog
                .iter()
                .filter(|i| i.kind == CatalogKind::ProfileEffect)
                .count(),
            app_state
                .collectibles_catalog
                .iter()
                .filter(|i| i.kind == CatalogKind::ProfileFrame)
                .count(),
        ];
        let tab_picker = decorations_tabs(theme, tab_idx);
        let counts_note = form::note(
            theme,
            format!(
                "Loaded catalog: {} Avatar Decorations · {} Nameplates · {} Profile Effects · {} Profile Frames",
                tab_counts[0], tab_counts[1], tab_counts[2], tab_counts[3]
            ),
        );

        let search_row = row![
            controls::field(
                theme,
                SEARCH_ID,
                "Search decorations by name, category, or SKU...",
                &ui.search,
                false,
                true,
            )
            .on_input(|v| msg(Event::Search(v)))
            .width(Length::Fill),
            action(
                theme,
                if app_state.collectibles_loading {
                    "Loading..."
                } else {
                    "Refresh"
                },
                Kind::Plain,
                (!app_state.collectibles_loading).then_some(msg(Event::RefreshCatalog)),
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let custom_placeholder = match ui.tab {
            Tab::AvatarDecorations => "Asset hash (e.g. a_c3cffc...), SKU ID, or CDN URL...",
            Tab::Nameplates => "Numeric Nameplate SKU ID or full CDN URL...",
            Tab::ProfileEffects => "Numeric Profile Effect SKU ID...",
            Tab::ProfileFrames => "Numeric Profile Frame SKU ID...",
        };
        let mut custom_group = column![
            form::heading(theme, "CUSTOM ASSET HASH / SKU / CDN URL"),
            row![
                controls::field(
                    theme,
                    CUSTOM_ID,
                    custom_placeholder,
                    &ui.custom_input,
                    false,
                    true,
                )
                .on_input(|v| msg(Event::CustomInput(v)))
                .on_submit(msg(Event::ApplyCustom))
                .width(Length::Fill),
                action(
                    theme,
                    "Apply Local",
                    Kind::Primary,
                    Some(msg(Event::ApplyCustom)),
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(6);
        if let Some(err) = &ui.custom_error {
            custom_group = custom_group.push(form::error(theme, err.as_str()));
        }

        // Paginated, animated catalog grid.
        let total = matching_count(&app_state.collectibles_catalog, ui);
        let total_pages = total.div_ceil(PAGE_SIZE).max(1);
        let current_page = ui.page.min(total_pages - 1);
        let items = visible_page_items(&app_state.collectibles_catalog, ui);

        let pager = || -> Element<'a, Message> {
            row![
                text(format!(
                    "Showing {}–{} of {} (Page {} / {})",
                    if total == 0 {
                        0
                    } else {
                        current_page * PAGE_SIZE + 1
                    },
                    (current_page * PAGE_SIZE + items.len()).min(total),
                    total,
                    current_page + 1,
                    total_pages,
                ))
                .size(12)
                .color(theme.muted)
                .width(Length::Fill),
                action(
                    theme,
                    "Prev",
                    Kind::Plain,
                    (current_page > 0).then_some(msg(Event::PrevPage)),
                ),
                action(
                    theme,
                    "Next",
                    Kind::Plain,
                    (current_page + 1 < total_pages).then_some(msg(Event::NextPage)),
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
        };

        let mut catalog_col = column![].spacing(10);
        if let Some(note) = &app_state.collectibles_note {
            catalog_col = catalog_col.push(form::note(theme, note.as_str()));
        }
        if total > PAGE_SIZE {
            catalog_col = catalog_col.push(pager());
        }
        if app_state.collectibles_loading && items.is_empty() {
            catalog_col = catalog_col.push(form::note(
                theme,
                "Loading full Discord collectibles & profile effects catalog (read-only)...",
            ));
        } else if items.is_empty() {
            catalog_col = catalog_col.push(form::note(
                theme,
                "No items matched. Click Refresh to load Discord's catalog, browse servers to collect seen decorations, or paste a custom asset hash / SKU above.",
            ));
        } else {
            let grid_columns = if preview_w >= 620.0 {
                4
            } else if preview_w >= 440.0 {
                3
            } else {
                2
            };
            for chunk in items.chunks(grid_columns) {
                let mut r = row![].spacing(10).width(Length::Fill);
                for item in chunk {
                    let selected = match item.kind {
                        CatalogKind::AvatarDecoration => {
                            local.avatar_decoration.as_deref() == Some(item.picture.as_str())
                        }
                        CatalogKind::Nameplate => {
                            local.nameplate_picture.as_deref() == Some(item.picture.as_str())
                        }
                        CatalogKind::ProfileEffect => {
                            local.profile_effect_sku.as_deref() == Some(item.sku.as_str())
                        }
                        CatalogKind::ProfileFrame => {
                            local.profile_frame_sku.as_deref() == Some(item.sku.as_str())
                        }
                    };
                    let press = match item.kind {
                        CatalogKind::AvatarDecoration => msg(Event::SelectAvatarDecoration {
                            picture: item.picture.clone(),
                            label: item.name.clone(),
                        }),
                        CatalogKind::Nameplate => msg(Event::SelectNameplate {
                            picture: item.picture.clone(),
                            palette: item.extra.clone(),
                            label: item.name.clone(),
                        }),
                        CatalogKind::ProfileEffect => msg(Event::SelectProfileEffect {
                            sku: item.sku.clone(),
                            label: item.name.clone(),
                        }),
                        CatalogKind::ProfileFrame => msg(Event::SelectProfileFrame {
                            sku: item.sku.clone(),
                            label: item.name.clone(),
                        }),
                    };

                    // Animate previews across all 4 tabs using Yapfast's existing
                    // animated APNG/WebP pipeline.
                    let thumb: Element<'a, Message> = match item.kind {
                        CatalogKind::AvatarDecoration => container(
                            self.cx.face(
                                crate::pictures::Face::new(
                                    app_state.account_avatar.as_deref(),
                                    active_name,
                                    52.0,
                                )
                                .decoration(Some(item.picture.as_str()), true),
                            ),
                        )
                        .width(68)
                        .height(68)
                        .center(68)
                        .into(),
                        CatalogKind::Nameplate => {
                            if let Some(vis) = animated_or_still(
                                self.cx,
                                Some(&item.picture),
                                item.animated_picture.as_deref(),
                                136.0,
                                44.0,
                                true,
                                6.0,
                            ) {
                                container(vis)
                                    .width(136)
                                    .height(44)
                                    .clip(true)
                                    .style(|_| rounded(Color::from_rgba(0.0, 0.0, 0.0, 0.25), 6))
                                    .into()
                            } else {
                                container(text("Loading...").size(10).color(theme.muted))
                                    .width(136)
                                    .height(44)
                                    .align_x(Alignment::Center)
                                    .align_y(Alignment::Center)
                                    .style(move |_| rounded(theme.sunken, 6))
                                    .into()
                            }
                        }
                        CatalogKind::ProfileEffect => {
                            let (ew, eh) = (96.0, 128.0);
                            if let Some(vis) = animated_or_still(
                                self.cx,
                                Some(&item.picture),
                                item.animated_picture.as_deref(),
                                ew,
                                eh,
                                true,
                                8.0,
                            ) {
                                container(vis)
                                    .width(ew)
                                    .height(eh)
                                    .clip(true)
                                    .style(|_| {
                                        rounded(
                                            Color::from_rgba(
                                                30.0 / 255.0,
                                                31.0 / 255.0,
                                                34.0 / 255.0,
                                                0.95,
                                            ),
                                            8,
                                        )
                                    })
                                    .into()
                            } else {
                                container(text("Loading...").size(10).color(theme.muted))
                                    .width(ew)
                                    .height(eh)
                                    .align_x(Alignment::Center)
                                    .align_y(Alignment::Center)
                                    .style(move |_| rounded(theme.sunken, 8))
                                    .into()
                            }
                        }
                        CatalogKind::ProfileFrame => {
                            let (fw, fh) = (96.0, 112.0);
                            let chat_layers: Vec<yapfast_core::chat::ProfileFrameLayer> =
                                collectibles::catalog_frame_layers(&item.sku)
                                    .map(|layers| layers.iter().map(Into::into).collect())
                                    .unwrap_or_default();
                            if let Some(mini) = crate::profile::cosmetic::frame_tile_layers(
                                self.cx,
                                &chat_layers,
                                Size::new(fw, fh),
                            ) {
                                container(mini)
                                    .width(fw)
                                    .height(fh)
                                    .style(|_| {
                                        rounded(
                                            Color::from_rgba(
                                                30.0 / 255.0,
                                                31.0 / 255.0,
                                                34.0 / 255.0,
                                                0.95,
                                            ),
                                            8,
                                        )
                                    })
                                    .into()
                            } else if let Some(vis) = animated_or_still(
                                self.cx,
                                Some(&item.picture),
                                item.animated_picture.as_deref(),
                                fw,
                                fh,
                                false,
                                8.0,
                            ) {
                                container(vis)
                                    .width(fw)
                                    .height(fh)
                                    .clip(true)
                                    .style(|_| {
                                        rounded(
                                            Color::from_rgba(
                                                30.0 / 255.0,
                                                31.0 / 255.0,
                                                34.0 / 255.0,
                                                0.95,
                                            ),
                                            8,
                                        )
                                    })
                                    .into()
                            } else {
                                container(text("Loading...").size(10).color(theme.muted))
                                    .width(fw)
                                    .height(fh)
                                    .align_x(Alignment::Center)
                                    .align_y(Alignment::Center)
                                    .style(move |_| rounded(theme.sunken, 8))
                                    .into()
                            }
                        }
                    };

                    let border_col = if selected { theme.accent } else { theme.line };
                    let bg = if selected {
                        faded(theme.accent, 0.16)
                    } else {
                        theme.raised
                    };
                    let card_content = column![
                        thumb,
                        text(&item.name)
                            .size(12)
                            .font(if selected { SEMIBOLD } else { MEDIUM })
                            .color(theme.text)
                            .wrapping(text::Wrapping::None),
                        text(&item.category)
                            .size(10)
                            .color(theme.muted)
                            .wrapping(text::Wrapping::None),
                    ]
                    .spacing(4)
                    .align_x(Alignment::Center)
                    .width(Length::Fill);

                    let card = button(
                        container(card_content)
                            .padding(8)
                            .width(Length::Fill)
                            .clip(true),
                    )
                    .padding(0)
                    .width(Length::FillPortion(1))
                    .on_press(press)
                    .style(move |_, status| {
                        let hovered = matches!(status, button::Status::Hovered);
                        button::Style {
                            background: Some(
                                if hovered && !selected {
                                    faded(theme.accent, 0.08)
                                } else {
                                    bg
                                }
                                .into(),
                            ),
                            border: Border {
                                color: if hovered { theme.accent } else { border_col },
                                width: if selected { 2.0 } else { 1.0 },
                                radius: 8.0.into(),
                            },
                            text_color: theme.text,
                            ..Default::default()
                        }
                    });
                    r = r.push(card);
                }
                for _ in chunk.len()..grid_columns {
                    r = r.push(Space::new().width(Length::FillPortion(1)));
                }
                catalog_col = catalog_col.push(r);
            }
            if total > PAGE_SIZE {
                catalog_col = catalog_col.push(pager());
            }
        }

        form::page([
            form::note(
                theme,
                "Strictly client-side cosmetics (Avatar Decorations, Nameplates, Profile Effects, Profile Frames, Custom Banner, Animated Avatar, Theme Colors, and Display Name Style). Never modifies your Discord profile.",
            ),
            preview_card.into(),
            form::rule(theme),
            media_group.into(),
            form::rule(theme),
            form::group([
                form::heading(theme, "COSMETIC TYPE"),
                tab_picker,
                counts_note,
            ]),
            custom_group.into(),
            form::rule(theme),
            form::group([
                form::heading(theme, "CATALOG"),
                search_row.into(),
                catalog_col.into(),
            ]),
        ])
    }
}

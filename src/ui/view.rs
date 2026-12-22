//! Rendu : écran de connexion, barre latérale, messages, fil, saisie.
//!
//! La mise en page suit celle du client web Mattermost et ses couleurs
//! viennent du thème de l'utilisateur (voir `theme.rs`).

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, TitleBar,
    avatar::Avatar,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Enter, Escape, IndentInline, Input, MoveDown, MoveUp, Paste, Textarea},
    message_scroller::MessageScroller,
    text::TextView,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use super::{ChatApp, FilesTab, Pane, PanelKind, PickerTarget, Screen, SidebarResize, search_tokens};
use crate::api::{Channel, FileInfo, Post, User, human_size};
use crate::backend::group_reactions;
use crate::editor::Format;
use crate::fonts::{self, TitleFont as _, TypeScale as _};
use crate::rich::{self, CodeEventKind, Embed};
use crate::sidebar::{self, Section};
use crate::theme::Palette;
use crate::{emoji, markdown};
use gpui_kit::base::text::CodeBlock;
use gpui_kit::component::text::{MarkdownNode, MarkdownParseContext, MarkdownPlugin, markdown_ast};

pub(super) mod bookmarks;
pub(super) mod dialogs;
pub(super) mod help;
pub(super) mod manage;
pub(super) mod messaging;
pub(super) mod presence;
pub(super) mod settings;
pub(super) mod teams;
pub(super) mod update;

/// Réactions proposées dans la barre d'actions d'un message.
const QUICK_REACTIONS: [&str; 3] = ["+1", "heart", "joy"];

const TEAM_BAR_WIDTH: f32 = 64.;
/// Pastille des mentions d'une autre équipe : bleu franc, lisible sur tous les thèmes.
const TEAM_BADGE_BLUE: Hsla = Hsla { h: 0.6, s: 0.85, l: 0.52, a: 1. };
const THREAD_WIDTH: f32 = 440.;
const AVATAR: f32 = 36.;
/// Height of the channel header.
const HEADER_HEIGHT: f32 = 104.;
/// Height of the coloured band at the top of a profile card.
const PROFILE_BANNER: f32 = 62.;
/// Space left above and below a run of inline replies, outside its panel.
const THREAD_GAP: f32 = 8.;

impl ChatApp {
    // ------------------------------------------------------------------
    // Éléments communs
    // ------------------------------------------------------------------

    fn status_of(&self, user_id: &str) -> &str {
        self.statuses.get(user_id).map(String::as_str).unwrap_or("offline")
    }

    fn status_color(&self, user_id: &str) -> Hsla {
        let p = &self.palette;
        match self.status_of(user_id) {
            "online" => p.online,
            "away" => p.away,
            "dnd" => p.dnd,
            // Opaque : un gris transparent laissait voir la photo dessous.
            _ => p.center_bg.blend(p.center_color.opacity(0.38)),
        }
    }

    fn status_label(&self, user_id: &str) -> SharedString {
        match self.status_of(user_id) {
            "online" => t!("status.online"),
            "away" => t!("status.away"),
            "dnd" => t!("status.dnd"),
            _ => t!("status.offline"),
        }
        .into()
    }

    /// Avatar avec pastille de présence ; `ring` = couleur du fond derrière.
    fn avatar(&self, user_id: &str, size: f32, ring: Hsla) -> impl IntoElement {
        let size = px(size);
        let mut avatar = Avatar::new().name(self.user_name(user_id)).size(size);
        if let Some(image) = self.avatars.get(user_id) {
            avatar = avatar.src(image.clone());
        }
        let dot = (size * 0.4).max(px(10.));
        div().relative().flex_none().size(size).child(avatar).child(
            div()
                .absolute()
                .right(-px(3.))
                .bottom(-px(3.))
                .size(dot)
                .rounded_full()
                .border_2()
                .border_color(ring)
                .bg(self.status_color(user_id)),
        )
    }

    /// The picture beside a message: its author's, or for a webhook message
    /// the integration's icon, as in the web client.
    fn post_avatar(&self, post: &Post, size: f32, ring: Hsla) -> AnyElement {
        if rich::webhook_icon(post).is_none() {
            return self.avatar(&post.user_id, size, ring).into_any_element();
        }
        let p = self.palette;
        let size = px(size);
        let icon = self.webhook_icon_url(post).and_then(|url| self.external_images.get(&url).cloned());
        div()
            .flex_none()
            .size(size)
            .rounded_full()
            .overflow_hidden()
            .map(|el| match icon {
                Some(image) => el.child(img(image).size_full().object_fit(ObjectFit::Cover)),
                None => el
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(p.center_color.opacity(0.08))
                    .text_color(p.muted())
                    .child(Icon::new(IconName::Webhook).size(size * 0.55)),
            })
            .into_any_element()
    }

    // ------------------------------------------------------------------
    // Connexion
    // ------------------------------------------------------------------

    fn render_login(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let connecting = self.screen == Screen::Connecting;
        let busy = self.login_busy;
        let label = |text: SharedString| div().secondary_size().font_semibold().child(text);
        let separator = |text: SharedString| {
            h_flex()
                .gap_3()
                .py_1()
                .child(div().flex_1().h(px(1.)).bg(p.border()))
                .child(div().caption_size().text_color(p.muted()).child(text))
                .child(div().flex_1().h(px(1.)).bg(p.border()))
        };

        let token_section = if self.show_token {
            v_flex()
                .gap_2()
                .child(label(t!("login.token").into()))
                .child(Input::new(&self.token_input).mask_toggle())
                .child(
                    Button::new("connect-token")
                        .outline()
                        .label(t!("login.connect_token"))
                        .on_click(cx.listener(|this, _, window, cx| this.connect(window, cx))),
                )
                .into_any_element()
        } else {
            div()
                .id("show-token")
                .caption_size()
                .text_color(p.link)
                .cursor_pointer()
                .hover(|s| s.underline())
                .child(t!("login.use_token"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show_token = true;
                    cx.notify();
                }))
                .into_any_element()
        };

        // The servers the user is signed in to: one click shows one again.
        let known: Vec<AnyElement> = self
            .servers
            .iter()
            .map(|server| {
                let url = server.server_url.clone();
                h_flex()
                    .id(SharedString::from(format!("known-{}", server.server_url)))
                    .role(Role::Button)
                    .h(px(38.))
                    .px_3()
                    .gap_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.border())
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover()))
                    .secondary_size()
                    .font_semibold()
                    .child(Icon::new(IconName::LogIn).size(px(15.)).text_color(p.muted()))
                    .child(div().flex_1().truncate().child(server_host(&server.server_url)))
                    .on_click(cx.listener(move |this, _, window, cx| this.switch_server(url.clone(), window, cx)))
                    .into_any_element()
            })
            .collect();

        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .bg(p.brand)
            // Grand dégradé façon « hero », des couleurs du thème.
            .bg(linear_gradient(
                135.,
                linear_color_stop(shade(p.brand, -0.04, -0.06), 0.),
                linear_color_stop(p.button_bg, 1.),
            ))
            .child(
                v_flex()
                    .id("login-card")
                    .w(px(440.))
                    .max_h_full()
                    .overflow_y_scroll()
                    .gap_3()
                    .p_8()
                    .rounded(px(8.))
                    .bg(p.center_bg)
                    .text_color(p.center_color)
                    .shadow_lg()
                    .child(div().text_2xl().font_bold().title_font().child(t!("sso.window_title")))
                    .when(!known.is_empty(), |el| {
                        el.child(label(t!("servers.signed_in").into()))
                            .children(known)
                            .child(separator(t!("servers.or_another").into()))
                    })
                    .child(label(t!("login.server").into()))
                    .child(Input::new(&self.url_input))
                    .child(
                        Button::new("login-browser")
                            .primary()
                            .label(if busy == Some("browser") {
                                t!("login.finish_in_window")
                            } else {
                                t!("login.via_mattermost")
                            })
                            .loading(busy == Some("browser") || connecting)
                            .on_click(cx.listener(|this, _, window, cx| this.login_browser(window, cx))),
                    )
                    .child(div().caption_size().text_color(p.muted()).child(t!("login.via_mattermost_hint")))
                    .child(separator(t!("login.or_email").into()))
                    .child(label(t!("login.email").into()))
                    .child(Input::new(&self.email_input))
                    .child(label(t!("login.password").into()))
                    .child(Input::new(&self.password_input).mask_toggle())
                    .when(self.show_mfa, |el| {
                        el.child(label(t!("login.mfa_code").into())).child(Input::new(&self.mfa_input))
                    })
                    .child(
                        Button::new("login-password")
                            .outline()
                            .label(t!("login.sign_in"))
                            .loading(busy == Some("password"))
                            .on_click(cx.listener(|this, _, window, cx| this.login_password(window, cx))),
                    )
                    .when_some(self.error.clone(), |el, err| {
                        el.child(div().secondary_size().text_color(p.error).child(err))
                    })
                    .child(separator(t!("login.advanced").into()))
                    .child(token_section)
                    .child(div().caption_size().text_color(p.muted()).child(t!("login.remembered"))),
            )
    }

    // ------------------------------------------------------------------
    // Barre des équipes et barre latérale
    // ------------------------------------------------------------------

    /// Another server the user is signed in to: a click shows it, a right
    /// click offers to sign out of it.
    fn render_server_tile(&self, server: &crate::credentials::Server, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let host = server_host(&server.server_url);
        let initials: String = host.chars().filter(|c| c.is_alphanumeric()).take(2).collect::<String>().to_uppercase();
        let (url, forgotten) = (server.server_url.clone(), server.server_url.clone());
        let entity = cx.entity();
        let name: SharedString = host.clone().into();
        div()
            .id(SharedString::from(format!("server-{}", server.server_url)))
            .role(Role::Button)
            .aria_label(t!("servers.switch", host = host).to_string())
            .flex_none()
            .size(px(super::TEAM_ICON + 8.))
            .p(px(4.))
            .cursor_pointer()
            .opacity(0.7)
            .hover(|s| s.opacity(1.))
            .child(
                div()
                    .size_full()
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_dashed()
                    .border_color(p.sidebar_text.opacity(0.45))
                    .text_color(p.sidebar_text)
                    .secondary_size()
                    .font_bold()
                    .child(initials),
            )
            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(name.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, window, cx| this.switch_server(url.clone(), window, cx)))
            .context_menu(move |menu, _, _| {
                let (entity, url) = (entity.clone(), forgotten.clone());
                menu.item(
                    PopupMenuItem::new(t!("servers.forget"))
                        .icon(Icon::new(IconName::LogOut))
                        .on_click(move |_, _, cx| entity.update(cx, |this, cx| this.forget_server(url.clone(), cx))),
                )
            })
            .into_any_element()
    }

    fn render_team_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let current = self.team_id.clone();
        let tb = p.sidebar_bg;
        let others: Vec<AnyElement> = self
            .servers
            .iter()
            .filter(|server| Some(&server.server_url) != self.server_url.as_ref())
            .map(|server| self.render_server_tile(server, cx))
            .collect();
        // Under the teams: one more team, or one more server.
        let add_button = {
            let entity = cx.entity();
            plus_button("team-bar-add", p.sidebar_text, 32.)
                .accessibility_label(t!("servers.add_tooltip"))
                .tooltip(t!("servers.add_tooltip"))
                .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                    let (join, add) = (entity.clone(), entity.clone());
                    menu.min_w(px(240.))
                        .item(
                            PopupMenuItem::new(t!("servers.join_team"))
                                .icon(Icon::new(IconName::Users))
                                .on_click(move |_, _, cx| join.update(cx, |this, cx| this.open_join_team(cx))),
                        )
                        .item(
                            PopupMenuItem::new(t!("servers.add"))
                                .icon(Icon::new(IconName::Link))
                                .on_click(move |_, window, cx| add.update(cx, |this, cx| this.add_server(window, cx))),
                        )
                })
        };
        {
            v_flex()
                .w(px(TEAM_BAR_WIDTH))
                .h_full()
                .flex_none()
                .items_center()
                .gap_2()
                .pt_3()
                .bg(tb)
                .border_r_1()
                .border_color(p.border())
                .children(self.teams.iter().map(|team| {
                    let active = current.as_deref() == Some(&team.id);
                    let id = team.id.clone();
                    let initials: String = team
                        .display_name
                        .split_whitespace()
                        .filter_map(|w| w.chars().next())
                        .take(2)
                        .collect::<String>()
                        .to_uppercase();
                    // Pastilles : rien pour l'équipe affichée (ses canaux le montrent).
                    let (unread, mentions) = if active {
                        (false, 0)
                    } else {
                        self.team_unreads.get(&team.id).copied().unwrap_or((false, 0))
                    };
                    let face: AnyElement = match self.team_icons.get(&team.id) {
                        // The image fills the tile, on white for a logo with a
                        // transparent background.
                        Some(icon) => div()
                            .size_full()
                            .rounded(px(9.))
                            .bg(white())
                            .child(img(icon.clone()).size_full().rounded(px(9.)).object_fit(ObjectFit::Cover))
                            .into_any_element(),
                        None => div()
                            .size_full()
                            .rounded(px(9.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(p.sidebar_text.opacity(if active { 0.24 } else { 0.12 }))
                            .text_color(p.sidebar_text)
                            .secondary_size()
                            .font_bold()
                            .hover(|s| s.bg(p.sidebar_text.opacity(0.24)))
                            .child(initials)
                            .into_any_element(),
                    };
                    let tile = div()
                        .id(SharedString::from(format!("team-{}", team.id)))
                        .role(Role::Tab)
                        .aria_selected(active)
                        .aria_label(if mentions > 0 {
                            format!("{}, {}", team.display_name, a11y_mentions(mentions))
                        } else {
                            team.display_name.clone()
                        })
                        .flex_none()
                        .relative()
                        .size(px(super::TEAM_ICON + 8.))
                        .p(px(2.))
                        .rounded(px(13.))
                        .border_2()
                        // The open team wears a ring in the accent colour, clear
                        // of its icon. The others are shown in full, not dimmed.
                        .border_color(if active { p.button_bg } else { transparent_black() })
                        .cursor_pointer()
                        .when(!active, |el| el.hover(|s| s.border_color(p.sidebar_text.opacity(0.28))))
                        .child(face)
                        // Mentions : compteur ; sinon simple pastille de non-lus.
                        .when(mentions > 0, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .top(-px(7.))
                                    .right(-px(7.))
                                    .min_w(px(20.))
                                    .h(px(20.))
                                    .px_1()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .border_2()
                                    .border_color(tb)
                                    .bg(TEAM_BADGE_BLUE)
                                    .text_color(white())
                                    .caption_size()
                                    .line_height(px(16.))
                                    .pb(px(1.))
                                    .font_bold()
                                    .child(centered_digits(
                                        if mentions > 99 { "99+".to_string() } else { mentions.to_string() },
                                        fonts::CAPTION,
                                        cx,
                                    )),
                            )
                        })
                        .when(unread && mentions == 0, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .top(-px(4.))
                                    .right(-px(4.))
                                    .size(px(12.))
                                    .rounded_full()
                                    .border_2()
                                    .border_color(tb)
                                    .bg(p.sidebar_unread),
                            )
                        })
                        .tooltip({
                            let name: SharedString = team.display_name.clone().into();
                            move |window, cx| gpui_kit::component::tooltip::Tooltip::new(name.clone()).build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| this.select_team(id.clone(), cx)));
                    // A short mark on the edge for a team with something unread:
                    // the ring already tells which team is open.
                    let pill = (unread || mentions > 0).then(|| {
                        div()
                            .absolute()
                            .left_0()
                            .top(px((super::TEAM_ICON + 8. - 10.) / 2.))
                            .w(px(4.))
                            .h(px(10.))
                            .rounded_r(px(4.))
                            .bg(p.sidebar_text)
                    });
                    div().relative().w_full().flex().justify_center().children(pill).child(tile)
                }))
                .when(!others.is_empty(), |el| {
                    el.child(div().flex_none().w(px(24.)).h(px(1.)).bg(p.border())).children(others)
                })
                .child(add_button)
        }
    }

    pub(super) fn sidebar_sections(&self) -> Vec<Section> {
        sidebar::build(&sidebar::Input {
            channels: &self.channels,
            categories: &self.categories,
            prefs: &self.prefs,
            current: self.channel_id.as_deref(),
            sticky_unread: self.sticky_unread.as_deref(),
            unread_only: self.unread_filter,
            unreads_collapsed: self.settings.unreads_collapsed,
            closed: &self.closed_dms(),
            title: |c| self.channel_title(c),
        })
    }

    fn render_channel_row(&self, channel_id: &str, manual: Option<&str>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.palette;
        let state = self.channels.get(channel_id)?;
        let channel = &state.channel;
        let selected = self.channel_id.as_deref() == Some(channel_id);
        let unread = state.shows_unread();

        let text_color = if selected {
            p.sidebar_active_text
        } else if unread {
            p.sidebar_unread
        } else {
            p.sidebar_text.opacity(if state.muted { 0.4 } else { 0.64 })
        };

        let ring = if selected { p.sidebar_bg.blend(sidebar_selected(&p)) } else { p.sidebar_bg };
        let icon: AnyElement = match channel.direct_partner(self.me_id()) {
            Some(partner) => self.avatar(&partner, 22., ring).into_any_element(),
            None => div()
                .when(state.muted, |el| el.opacity(0.45))
                .child(self.channel_badge(channel, 22., ring))
                .into_any_element(),
        };

        let draft = !selected && self.has_draft(channel_id);
        let menu = self.channel_menu(channel_id, state.muted, false, cx);
        // Lecteur d'écran : nom, mentions, non lu.
        let mut spoken = self.channel_title(channel);
        if state.mentions > 0 {
            spoken = format!("{spoken}, {}", a11y_mentions(state.mentions));
        } else if unread {
            spoken = format!("{spoken}, {}", t!("a11y.unread"));
        }
        let id = channel_id.to_string();
        Some(
            h_flex()
                .id(SharedString::from(format!("ch-{channel_id}")))
                .role(Role::Link)
                .aria_label(spoken)
                .aria_selected(selected)
                // Ne jamais rétrécir : avec beaucoup de canaux, la liste défile.
                .flex_none()
                .h(px(34.))
                .mx(px(10.))
                .px_2()
                .gap(px(10.))
                .rounded(px(9.))
                .cursor_pointer()
                .body_size()
                .text_color(text_color)
                .when(selected, |el| el.bg(sidebar_selected(&p)).font_semibold())
                .when(!selected, |el| el.hover(|s| s.bg(p.sidebar_hover)))
                .child(icon)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        // Unread: the heaviest weight of the text font, a clear
                        // step above the channel on screen.
                        .when(unread, |el| el.font_bold())
                        .child(self.channel_title(channel)),
                )
                .children(channel.direct_partner(self.me_id()).and_then(|partner| self.status_emoji(&partner, 15., cx)))
                .when(draft, |el| {
                    el.child(Icon::new(IconName::Pencil).size(px(13.)).text_color(p.sidebar_text.opacity(0.64)))
                })
                .when(state.mentions > 0, |el| {
                    el.child(
                        div()
                            .flex_none()
                            .min_w(px(20.))
                            .h(px(18.))
                            .px_1p5()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .caption_size()
                            .line_height(px(18.))
                            // Chiffres de la police un peu bas dans leur ligne : 1 px de rattrapage.
                            .pb(px(2.))
                            .font_bold()
                            .bg(p.mention_bg)
                            .text_color(p.mention_color)
                            .child(centered_digits(state.mentions.to_string(), fonts::CAPTION, cx)),
                    )
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_channel(id.clone(), cx);
                    this.focus_composer(window, cx);
                }))
                // Catégorie triée à la main : glisser un canal sur un autre prend sa place.
                .when_some(manual.map(str::to_string), |el, category_id| {
                    let dragged = super::DraggedChannel {
                        channel_id: channel_id.to_string(),
                        title: self.channel_title(channel).into(),
                        bg: p.sidebar_hover,
                        fg: p.sidebar_text,
                    };
                    let target = channel_id.to_string();
                    el.on_drag(dragged, |d, _, _, cx| cx.new(|_| d.clone()))
                        .drag_over::<super::DraggedChannel>(move |s, _, _, _| {
                            s.bg(p.sidebar_text.opacity(0.18)).border_color(p.sidebar_active_border)
                        })
                        .on_drop(cx.listener(move |this, d: &super::DraggedChannel, _, cx| {
                            this.move_channel(&d.channel_id, &category_id, &target, cx)
                        }))
                })
                // Clic droit : options du canal.
                .context_menu(menu)
                .into_any_element(),
        )
    }

    /// Options d'un canal (clic droit dans la barre latérale, « ⋯ » de l'en-tête).
    fn channel_menu(
        &self,
        channel_id: &str,
        muted: bool,
        panels: bool,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let entity = cx.entity();
        let id = channel_id.to_string();
        let favorite = self.is_favorite(channel_id);
        let unread = self.channels.get(channel_id).is_some_and(|c| c.shows_unread());
        let direct = self.channels.get(channel_id).is_some_and(|c| c.channel.is_direct() || c.channel.is_group());
        move |menu, _, _| {
            let act = |label: &str, icon: IconName, f: fn(&mut ChatApp, String, &mut Context<ChatApp>)| {
                let (entity, id) = (entity.clone(), id.clone());
                PopupMenuItem::new(label.to_string())
                    .icon(Icon::new(icon))
                    .on_click(move |_, _, cx| entity.update(cx, |this, cx| f(this, id.clone(), cx)))
            };
            let mut menu = menu.min_w(px(220.));
            if panels {
                menu = menu
                    .item(act(&t!("panels.pinned"), IconName::Pin, |this, _, cx| this.show_pinned(cx)))
                    .item(act(&t!("panels.saved"), IconName::Bookmark, |this, _, cx| this.show_saved(cx)))
                    .separator();
            }
            if unread {
                menu = menu.item(act(&t!("channel_menu.mark_read"), IconName::CheckCheck, |this, id, cx| {
                    this.mark_channels_read(vec![id], cx)
                }));
            }
            menu = menu
                .item(act(
                    &if favorite { t!("channel_menu.unfavorite") } else { t!("channel_menu.favorite") },
                    IconName::Star,
                    |this, id, cx| this.toggle_favorite(id, cx),
                ))
                .item(act(
                    &if muted { t!("channel_menu.unmute") } else { t!("channel_menu.mute") },
                    if muted { IconName::Bell } else { IconName::BellOff },
                    |this, id, cx| this.toggle_muted(id, cx),
                ))
                .item(act(&t!("channel_menu.notifications"), IconName::BellRing, |this, id, cx| {
                    this.open_notify_dialog(id, cx)
                }))
                .item(act(&t!("channel_menu.copy_link"), IconName::Link, |this, id, cx| {
                    this.copy_channel_link(&id, cx)
                }));
            if !direct {
                let (eb, bid) = (entity.clone(), id.clone());
                menu = menu.item(PopupMenuItem::new(t!("bookmarks.add")).icon(Icon::new(IconName::Bookmark)).on_click(
                    move |_, window, cx| eb.update(cx, |this, cx| this.open_bookmark_dialog(bid.clone(), window, cx)),
                ));
                let (e, cid) = (entity.clone(), id.clone());
                menu = menu.item(
                    PopupMenuItem::new(t!("channel_menu.settings")).icon(Icon::new(IconName::Settings)).on_click(
                        move |_, window, cx| {
                            e.update(cx, |this, cx| this.open_channel_settings(cid.clone(), window, cx))
                        },
                    ),
                );
                if panels {
                    let (entity, id) = (entity.clone(), id.clone());
                    menu = menu.separator().item(
                        PopupMenuItem::new(t!("channel_menu.add_members"))
                            .icon(Icon::new(IconName::UserPlus))
                            .on_click(move |_, window, cx| {
                                entity.update(cx, |this, cx| this.open_add_members(id.clone(), window, cx))
                            }),
                    );
                }
                menu = menu
                    .separator()
                    .item(act(&t!("channel_menu.leave"), IconName::LogOut, |this, id, cx| this.leave_channel(id, cx)));
            } else {
                menu = menu.separator().item(act(
                    &t!("channel_menu.close_dm"),
                    IconName::MessageSquareX,
                    |this, id, cx| this.close_dm(id, cx),
                ));
            }
            menu
        }
    }

    fn render_sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let team_name = self
            .team_id
            .as_ref()
            .and_then(|id| self.teams.iter().find(|t| &t.id == id))
            .map(|t| t.display_name.clone())
            .unwrap_or_default();

        let mut list = v_flex()
            .id("channel-list")
            .role(Role::Navigation)
            .aria_label(t!("a11y.channels"))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pb_3()
            .children(self.render_threads_entry(cx));
        for section in self.sidebar_sections() {
            let category_id = section.id.clone();
            let group = SharedString::from(format!("catg-{}", section.id));
            let unreads = section.id == sidebar::UNREADS;
            // Sorting and "mark all as read" only make sense for a category.
            let options =
                (section.collapsible && !unreads).then(|| self.category_options(&section.id, group.clone(), cx));
            // Catégorie triée à la main : ses canaux se réordonnent par glisser-déposer.
            let manual =
                self.categories.iter().find(|c| c.id == section.id && c.sorting == "manual").map(|c| c.id.clone());
            let unread_inside = section.collapsed
                && if unreads {
                    self.channels.values().any(|s| s.shows_unread())
                } else {
                    self.categories.iter().find(|c| c.id == section.id).is_some_and(|c| {
                        c.channel_ids.iter().any(|id| self.channels.get(id).is_some_and(|s| s.shows_unread()))
                    })
                };
            let count = self
                .categories
                .iter()
                .find(|c| c.id == section.id)
                .map(|c| c.channel_ids.iter().filter(|id| self.channels.contains_key(*id)).count())
                .unwrap_or(section.total);
            let dm_section = self.categories.iter().any(|c| c.id == section.id && c.kind == "direct_messages");
            let header = h_flex()
                .id(SharedString::from(format!("cat-{}", section.id)))
                .group(group)
                .flex_none()
                .h(px(30.))
                .mt_4()
                .mb_0p5()
                .mx_2()
                .px_2()
                .gap_1p5()
                .rounded(px(6.))
                .secondary_size()
                .font_bold()
                .title_font()
                .text_color(p.sidebar_text.opacity(0.88))
                .child(div().flex_none().w(px(14.)).text_color(p.sidebar_text.opacity(0.5)).when(
                    section.collapsible,
                    |el| {
                        el.child(
                            Icon::new(if section.collapsed { IconName::ChevronRight } else { IconName::ChevronDown })
                                .size(px(13.)),
                        )
                    },
                ))
                .when(section.collapsible, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(p.sidebar_hover).text_color(p.sidebar_text))
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_category(&category_id, cx)))
                })
                .child(div().flex_none().child(section.title.clone()))
                .child(
                    div()
                        .flex_none()
                        .caption_size()
                        .font_semibold()
                        .text_color(p.sidebar_text.opacity(0.4))
                        .child(count.to_string()),
                )
                .when(unread_inside, |el| el.child(div().flex_none().size(px(7.)).rounded_full().bg(p.sidebar_unread)))
                .child(div().flex_1())
                .children(options)
                .when(dm_section, |el| {
                    el.child(
                        plus_button("dm-new", p.sidebar_text, 24.)
                            .accessibility_label(t!("direct.tooltip"))
                            .tooltip(t!("direct.tooltip"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_direct_dialog(window, cx)
                            })),
                    )
                });
            list = list.child(header);
            for channel_id in &section.channel_ids {
                if let Some(row) = self.render_channel_row(channel_id, manual.as_deref(), cx) {
                    list = list.child(row);
                }
            }
        }

        let me_id = self.me_id().to_string();
        let me_name = self.me.as_ref().map(User::display_name).unwrap_or_default();
        let status = if self.connected { self.my_status_line() } else { t!("sidebar.reconnecting").into() };
        let account_menu = self.account_menu(cx);

        let resize_handle = div()
            .id("sidebar-resize")
            .absolute()
            .top_0()
            .right_0()
            .w(px(7.))
            .h_full()
            .cursor(CursorStyle::ResizeLeftRight)
            .on_drag(SidebarResize, |_, _, _, cx| cx.new(|_| SidebarResize));

        let open_team = cx.listener(|this, _, _, cx| this.open_team_card(cx));
        // The plus of the sidebar: a new channel, a new category, an invitation.
        let create_button = {
            let entity = cx.entity();
            plus_button("sidebar-create", p.sidebar_header_text, 32.)
                .accessibility_label(t!("sidebar.create_tooltip"))
                .tooltip(t!("sidebar.create_tooltip"))
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                    let item = |label: &str, icon: IconName, kind: super::CreateKind| {
                        let entity = entity.clone();
                        PopupMenuItem::new(label.to_string()).icon(Icon::new(icon)).on_click(move |_, window, cx| {
                            entity.update(cx, |this, cx| this.open_create(kind, window, cx))
                        })
                    };
                    let (browse, direct) = (entity.clone(), entity.clone());
                    menu.min_w(px(240.))
                        .item(item(&t!("create.channel_title"), IconName::Hash, super::CreateKind::Channel))
                        .item(PopupMenuItem::new(t!("browse.title")).icon(Icon::new(IconName::Compass)).on_click(
                            move |_, window, cx| browse.update(cx, |this, cx| this.open_browse_dialog(window, cx)),
                        ))
                        .item(PopupMenuItem::new(t!("direct.title")).icon(Icon::new(IconName::SquarePen)).on_click(
                            move |_, window, cx| direct.update(cx, |this, cx| this.open_direct_dialog(window, cx)),
                        ))
                        .item(item(&t!("create.category_title"), IconName::FolderPlus, super::CreateKind::Category))
                        .separator()
                        .item(item(&t!("create.invite_title"), IconName::UserPlus, super::CreateKind::Invite))
                })
        };
        let goto = cx.listener(|this, _, window, cx| this.open_switcher(window, cx));
        v_flex()
            .relative()
            .w(px(self.settings.sidebar_width))
            .h_full()
            .flex_none()
            .bg(p.sidebar_bg)
            .border_r_1()
            .border_color(p.border())
            .text_color(p.sidebar_text)
            .child(
                h_flex()
                    .h(px(62.))
                    .flex_none()
                    .pl_2()
                    .pr_3()
                    .gap_2()
                    .text_color(p.sidebar_header_text)
                    .child(
                        h_flex()
                            .id("team-header")
                            .flex_1()
                            .min_w_0()
                            .h(px(44.))
                            .px_2()
                            .gap_1p5()
                            .rounded(px(8.))
                            .title_size()
                            .font_bold()
                            .title_font()
                            .cursor_pointer()
                            .hover(|s| s.bg(p.sidebar_header_text.opacity(0.06)))
                            .child(div().truncate().child(team_name))
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(px(15.))
                                    .text_color(p.sidebar_header_text.opacity(0.6)),
                            )
                            .when(self.demo, |el| {
                                el.child(
                                    div()
                                        .ml_1()
                                        .px_1p5()
                                        .rounded(px(4.))
                                        .bg(p.away)
                                        .text_color(black())
                                        .caption_size()
                                        .child(t!("sidebar.demo_badge")),
                                )
                            })
                            .on_click(open_team),
                    )
                    .child(create_button),
            )
            // Comme le client officiel : un champ qui ouvre le sélecteur (Ctrl+K).
            .child(
                h_flex()
                    .flex_none()
                    .px_3()
                    .pt_3()
                    .pb_1()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .id("goto-channel")
                            .flex_1()
                            .min_w_0()
                            .h(px(32.))
                            .px_3()
                            .gap_2()
                            .rounded(px(8.))
                            .bg(p.sidebar_text.opacity(0.08))
                            .hover(|s| s.bg(p.sidebar_text.opacity(0.13)))
                            .cursor_pointer()
                            .secondary_size()
                            .text_color(p.sidebar_text.opacity(0.7))
                            .child(Icon::new(IconName::Search).size(px(14.)))
                            .child(div().flex_1().truncate().child(t!("sidebar.goto_channel")))
                            // Raccourci affiché si la place le permet (à côté du filtre).
                            .when(self.settings.sidebar_width >= 300., |el| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .px_1p5()
                                        .rounded(px(5.))
                                        .border_1()
                                        .border_color(p.sidebar_text.opacity(0.2))
                                        .caption_size()
                                        .child("Ctrl K"),
                                )
                            })
                            .on_click(goto),
                    )
                    .child({
                        let on = self.unread_filter;
                        let label = if on { t!("sidebar.show_all") } else { t!("sidebar.unread_only") };
                        div()
                            .id("unread-filter")
                            .flex_none()
                            .size(px(32.))
                            .rounded(px(8.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .role(Role::Button)
                            .aria_label(SharedString::from(label.to_string()))
                            .aria_selected(on)
                            .bg(if on { p.sidebar_text.opacity(0.22) } else { p.sidebar_text.opacity(0.08) })
                            .hover(|s| s.bg(p.sidebar_text.opacity(0.16)))
                            .child(Icon::new(IconName::ListFilter).size(px(16.)).text_color(if on {
                                p.sidebar_text
                            } else {
                                p.sidebar_text.opacity(0.7)
                            }))
                            .tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(format!("{label} (Ctrl+Shift+U)"))
                                    .build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_unread_filter(cx)))
                    }),
            )
            .child(list)
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .mx(px(10.))
                    .mb(px(10.))
                    .p_2()
                    .rounded(px(12.))
                    .bg(p.sidebar_text.opacity(0.06))
                    .child(self.avatar(&me_id, 32., p.sidebar_bg.blend(p.sidebar_text.opacity(0.06))))
                    .child(
                        // Un clic : définir son statut personnalisé.
                        v_flex()
                            .id("me-status")
                            .flex_1()
                            .min_w_0()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(p.sidebar_hover))
                            .child(div().truncate().secondary_size().font_semibold().child(me_name))
                            .child(match self.status_line(&me_id, 13.).filter(|_| self.connected) {
                                Some(line) => {
                                    line.caption_size().text_color(p.sidebar_text.opacity(0.8)).into_any_element()
                                }
                                None => div()
                                    .truncate()
                                    .caption_size()
                                    .text_color(if self.connected { p.sidebar_text.opacity(0.64) } else { p.away })
                                    .child(status)
                                    .into_any_element(),
                            })
                            .on_click(cx.listener(|this, _, window, cx| this.open_status_dialog(window, cx))),
                    )
                    .child(account_menu),
            )
            .child(resize_handle)
    }

    /// « ⋯ » d'une catégorie : tri et « tout marquer comme lu ».
    fn category_options(&self, category_id: &str, group: SharedString, cx: &mut Context<Self>) -> AnyElement {
        let entity = cx.entity();
        let id = category_id.to_string();
        let category = self.categories.iter().find(|c| c.id == category_id);
        let sorting = category.map(|c| c.sorting.clone()).unwrap_or_default();
        let dm = category.is_some_and(|c| c.kind == "direct_messages");
        let custom = category.is_some_and(|c| c.kind == "custom");
        let muted = category.is_some_and(|c| c.muted);
        let p = self.palette;
        div()
            .invisible()
            .group_hover(group, |s| s.visible())
            .child(
                Button::new(SharedString::from(format!("catopt-{category_id}")))
                    .icon(Icon::new(IconName::Ellipsis).text_color(p.sidebar_text))
                    .ghost()
                    .xsmall()
                    .dropdown_menu(move |menu, _, _| {
                        let sort = |label: &str, value: &'static str, checked: bool| {
                            let (entity, id) = (entity.clone(), id.clone());
                            PopupMenuItem::new(label.to_string()).checked(checked).on_click(move |_, _, cx| {
                                entity.update(cx, |this, cx| this.set_category_sorting(&id, value, cx))
                            })
                        };
                        let alpha = sorting == "alpha" || sorting.is_empty();
                        let mut menu = menu
                            .min_w(px(240.))
                            .label(t!("category_menu.sort"))
                            .item(sort(&t!("category_menu.sort_alpha"), "alpha", alpha))
                            .item(sort(&t!("category_menu.sort_recent"), "recent", sorting == "recent"));
                        if !dm {
                            menu = menu.item(sort(&t!("category_menu.sort_manual"), "manual", sorting == "manual"));
                        }
                        if custom {
                            let (er, ir) = (entity.clone(), id.clone());
                            let (ed, id_d) = (entity.clone(), id.clone());
                            menu = menu
                                .separator()
                                .item(
                                    PopupMenuItem::new(t!("category_menu.rename"))
                                        .icon(Icon::new(IconName::Pencil))
                                        .on_click(move |_, window, cx| {
                                            er.update(cx, |this, cx| {
                                                this.open_category_dialog(ir.clone(), false, window, cx)
                                            })
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new(t!("category_menu.delete"))
                                        .icon(Icon::new(IconName::Trash))
                                        .on_click(move |_, window, cx| {
                                            ed.update(cx, |this, cx| {
                                                this.open_category_dialog(id_d.clone(), true, window, cx)
                                            })
                                        }),
                                );
                        }
                        let (entity2, id2) = (entity.clone(), id.clone());
                        let (entity, id) = (entity.clone(), id.clone());
                        menu.separator()
                            .item(
                                PopupMenuItem::new(if muted {
                                    t!("category_menu.unmute")
                                } else {
                                    t!("category_menu.mute")
                                })
                                .icon(Icon::new(if muted { IconName::Bell } else { IconName::BellOff }))
                                .on_click(move |_, _, cx| {
                                    entity2.update(cx, |this, cx| this.toggle_category_muted(&id2, cx))
                                }),
                            )
                            .item(
                                PopupMenuItem::new(t!("category_menu.mark_read"))
                                    .icon(Icon::new(IconName::CheckCheck))
                                    .on_click(move |_, _, cx| {
                                        entity.update(cx, |this, cx| this.mark_category_read(&id, cx))
                                    }),
                            )
                    }),
            )
            .into_any_element()
    }

    /// Menu du compte : statut et déconnexion.
    fn account_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.entity();
        let current = self.status_of(self.me_id()).to_string();
        let dnd_line = self.my_status_line();
        let p = self.palette;
        Button::new("account-menu")
            .icon(Icon::new(IconName::EllipsisVertical).text_color(p.sidebar_text))
            .ghost()
            .small()
            .accessibility_label(t!("account.tooltip"))
            .tooltip(t!("account.tooltip"))
            .dropdown_menu(move |menu, window, cx| {
                let status = |label: &str, value: &'static str, icon: IconName| {
                    let entity = entity.clone();
                    let color = match value {
                        "online" => p.online,
                        "away" => p.away,
                        "dnd" => p.dnd,
                        _ => p.muted(),
                    };
                    PopupMenuItem::new(label.to_string())
                        .icon(Icon::new(icon).text_color(color))
                        .checked(current == value)
                        .on_click(move |_, _, cx| entity.update(cx, |this, cx| this.set_status(value, cx)))
                };
                let entity = entity.clone();
                menu.min_w(px(220.))
                    .label(t!("account.status"))
                    .item(status(&t!("status.online"), "online", IconName::CircleCheck))
                    .item(status(&t!("status.away"), "away", IconName::Moon))
                    .submenu_with_icon(
                        Some(Icon::new(IconName::CircleMinus).text_color(p.dnd)),
                        if current == "dnd" { dnd_line.clone() } else { t!("status.dnd").into() },
                        window,
                        cx,
                        {
                            let entity = entity.clone();
                            move |menu, _, _| {
                                let menu = presence::DND_CHOICES.iter().fold(menu.min_w(px(200.)), |menu, choice| {
                                    let entity = entity.clone();
                                    menu.item(PopupMenuItem::new(presence::dnd_choice_label(choice)).on_click(
                                        move |_, _, cx| {
                                            let end = presence::dnd_end(choice, chrono::Local::now());
                                            entity.update(cx, |this, cx| this.set_status_until("dnd", end, cx))
                                        },
                                    ))
                                });
                                let entity = entity.clone();
                                menu.separator().item(PopupMenuItem::new(t!("dnd.custom")).on_click(
                                    move |_, window, cx| entity.update(cx, |this, cx| this.open_dnd_dialog(window, cx)),
                                ))
                            }
                        },
                    )
                    .item(status(&t!("status.offline"), "offline", IconName::Circle))
                    .separator()
                    .item({
                        let entity = entity.clone();
                        PopupMenuItem::new(t!("custom_status.menu"))
                            .icon(Icon::new(IconName::FaceSlightlySmiling))
                            .on_click(move |_, window, cx| {
                                entity.update(cx, |this, cx| this.open_status_dialog(window, cx))
                            })
                    })
                    .separator()
                    .item({
                        let entity = entity.clone();
                        PopupMenuItem::new(t!("settings.menu"))
                            .icon(Icon::new(IconName::Settings))
                            .on_click(move |_, window, cx| entity.update(cx, |this, cx| this.open_settings(window, cx)))
                    })
                    .separator()
                    .item(
                        PopupMenuItem::new(t!("account.log_out"))
                            .icon(Icon::new(IconName::LogOut))
                            .on_click(move |_, window, cx| entity.update(cx, |this, cx| this.logout(window, cx))),
                    )
            })
    }

    // ------------------------------------------------------------------
    // Messages
    // ------------------------------------------------------------------

    fn mentions_me(&self, post: &Post) -> bool {
        let Some(me) = &self.me else { return false };
        let needle = format!("@{}", me.username);
        if post.user_id != me.id && markdown::contains_keyword(&post.message, &self.mention_keywords) {
            return true;
        }
        post.user_id != me.id
            && post.message.match_indices(&needle).any(|(i, _)| {
                // « @jean » ne doit pas correspondre à « @jean.dupont ».
                !post.message[i + needle.len()..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))
            })
    }

    /// Une ligne de la liste des messages (canal ou fil).
    /// Heure d'un message, cliquable : montre le message dans son contexte.
    fn time_link(
        &self,
        entity: &Entity<Self>,
        pane: Pane,
        post: &Post,
        id: SharedString,
        label: String,
    ) -> Stateful<Div> {
        let (entity, post) = (entity.clone(), post.clone());
        div().id(id).cursor_pointer().hover(|s| s.underline()).child(label).on_click(move |_, window, cx| {
            cx.stop_propagation();
            let post = post.clone();
            entity.update(cx, |this, cx| this.on_time_click(pane, post, window, cx));
        })
    }

    /// Margin on each side of a conversation: wide in the channel, where the
    /// text needs air, narrow in the side panel and in a narrow window.
    fn gutter(&self, pane: Pane) -> f32 {
        if pane == Pane::Channel && self.viewport_w >= super::NARROW_PANELS { 44. } else { 20. }
    }

    /// The channel's own colour, taken from its name like its badge.
    fn channel_hue(&self) -> Option<f32> {
        let state = self.channels.get(self.channel_id.as_ref()?)?;
        Some(badge_color(&state.channel.name).h)
    }

    /// That colour as a light at the top of the conversation: the one
    /// gradient of the screen.
    fn channel_tint(&self) -> Option<Div> {
        let tint = hsla(self.channel_hue()?, 0.75, 0.55, 0.16);
        Some(div().absolute().top_0().left_0().right_0().h(px(170.)).bg(linear_gradient(
            180.,
            linear_color_stop(tint, 0.),
            linear_color_stop(tint.opacity(0.), 1.),
        )))
    }

    /// The integration a message speaks for, if it is not a person's own:
    /// the name a webhook goes by, or the bot account.
    pub(super) fn bot_identity(&self, post: &Post) -> Option<String> {
        let name = self.webhook_name(post);
        let bot = post.is_bot_post() || name.is_some() || self.users.get(&post.user_id).is_some_and(|u| u.is_bot);
        bot.then(|| name.unwrap_or_else(|| post.user_id.clone()))
    }

    /// The name a message goes out under: the one a webhook goes by, else its
    /// author's. A webhook is posted under the account of whoever set it up,
    /// whose name is not the one to show.
    pub(super) fn author_name(&self, post: &Post) -> String {
        self.webhook_name(post).unwrap_or_else(|| self.user_name(&post.user_id))
    }

    /// The name a webhook goes by, where the server lets webhooks choose one
    /// (`EnablePostUsernameOverride`).
    pub(super) fn webhook_name(&self, post: &Post) -> Option<String> {
        let allowed = self.server_config.get("EnablePostUsernameOverride").map(String::as_str) == Some("true");
        rich::override_username(post).filter(|_| allowed)
    }

    /// Whether two messages are told by the same voice, so that the second
    /// may go without its author's name. A webhook is posted under the account
    /// of whoever set it up: that person writing right after it is another
    /// voice, and must be named.
    pub(super) fn same_voice(&self, a: &Post, b: &Post) -> bool {
        a.user_id == b.user_id && self.bot_identity(a) == self.bot_identity(b)
    }

    fn render_post(&self, entity: &Entity<Self>, pane: Pane, ix: usize, cx: &App) -> AnyElement {
        let gutter = self.gutter(pane);
        // Where the rail of a thread runs: under the middle of the avatars.
        let thread_line = gutter + AVATAR / 2. - 1.;
        let list = match pane {
            Pane::Channel => &self.posts,
            Pane::Thread => match &self.thread {
                Some(t) => &t.posts,
                None => return div().into_any_element(),
            },
        };
        let Some(view) = list.get(ix) else {
            return div().into_any_element();
        };
        let p = self.palette;
        let post = &view.post;
        let me = self.me_id();
        let mine = post.user_id == me;
        // Réponse d'une commande « / » (« visible uniquement par vous ») : du
        // Markdown complet, avec ses sauts de ligne, pas un message système.
        let ephemeral = post.kind == "system_ephemeral";
        let prev = ix.checked_sub(1).and_then(|i| list.get(i)).map(|v| &v.post);

        // Threads shown in the channel (not collapsed): the messages of a
        // thread share a rail, and a reply away from its thread names it.
        let inline_threads = pane == Pane::Channel && !self.crt;
        let follows_thread = prev.is_some_and(|prev| prev.id == post.root_id || prev.root_id == post.root_id);
        let lone_reply = inline_threads && post.is_reply() && !follows_thread;
        let thread_replies = if inline_threads && !post.is_reply() {
            post.reply_count.max(list.iter().filter(|v| v.post.root_id == post.id).count() as i64)
        } else {
            0
        };
        let in_thread = inline_threads && (post.is_reply() || thread_replies > 0);

        let new_day = prev.is_none_or(|prev| day_of(prev.create_at) != day_of(post.create_at));
        let first_new = pane == Pane::Channel && self.first_new_index() == Some(ix);
        // Messages successifs du même auteur (< 5 min, même jour) : en-tête masqué.
        // A lone reply keeps its header: that is where it names its thread.
        let joins = |before: &Post, after: &Post, after_ix: usize| {
            day_of(before.create_at) == day_of(after.create_at)
                && !(pane == Pane::Channel && self.first_new_index() == Some(after_ix))
                && self.same_voice(before, after)
                && after.create_at - before.create_at < 5 * 60 * 1000
                && !before.is_system()
                && !after.is_system()
                // A message below the replies of a thread starts afresh.
                && !(inline_threads && before.is_reply() && !after.is_reply())
        };
        let compact = !lone_reply && prev.is_some_and(|prev| joins(prev, post, ix));

        let prefix = match pane {
            Pane::Channel => "c",
            Pane::Thread => "t",
        };
        // The day, and the "new messages" line before the first unread one.
        let separated = |row: AnyElement| -> AnyElement {
            if new_day || first_new {
                v_flex()
                    .w_full()
                    .when(new_day, |el| el.child(date_separator(post.create_at, gutter, &p)))
                    .when(first_new, |el| el.child(new_messages_separator(gutter, &p)))
                    .child(row)
                    .into_any_element()
            } else {
                row
            }
        };
        // Someone joined or left, a header changed: no one's speech.
        if post.is_system() && !ephemeral {
            // Notifications and system messages make one quiet run: no gap
            // between a line of one kind and a line of the other.
            let quiet = |p: &Post| p.kind != "system_ephemeral" && (p.is_system() || self.bot_identity(p).is_some());
            let follows = !new_day && !first_new && prev.is_some_and(quiet);
            return separated(self.render_system_line(post, prefix, follows, gutter));
        }
        let key = |what: &str| SharedString::from(format!("{prefix}-{what}-{}", post.id));
        let group = key("g");
        let being_edited = self.editing.as_ref().is_some_and(|(p, id)| *p == pane && *id == post.id);
        let confirming = self.confirm_delete.as_deref() == Some(post.id.as_str());
        let highlighted = self.mentions_me(post) || self.revealed.as_deref() == Some(post.id.as_str());

        let bot_name = self.webhook_name(post);
        // Bots (GitHub…) : longs messages réduits, dépliables.
        let is_bot =
            post.is_bot_post() || bot_name.is_some() || self.users.get(&post.user_id).is_some_and(|u| u.is_bot);
        let long_bot = is_bot && !ephemeral && bot_post_lines(post) > 3;
        let condensed = long_bot && !self.expanded_bots.contains(&post.id);
        // Messages successifs d'un même bot : un seul bloc, sans nom ni heure,
        // comme une suite de cartes (l'heure apparaît au survol).
        let bot_key = |p: &Post| self.bot_identity(p);
        let my_key = if is_bot && !ephemeral { bot_key(post) } else { None };
        let next = list.get(ix + 1).map(|v| &v.post);
        let run_prev = my_key.is_some()
            && !new_day
            && !first_new
            && prev.filter(|p| p.kind != "system_ephemeral").and_then(&bot_key) == my_key;
        let run_next = my_key.is_some()
            && next.is_some_and(|n| {
                day_of(n.create_at) == day_of(post.create_at)
                    && !(pane == Pane::Channel && self.first_new_index() == Some(ix + 1))
                    && n.kind != "system_ephemeral"
                    && bot_key(n) == my_key
            });
        let bot_block = my_key.is_some();
        // A system line right after a notification continues its run.
        let then_system = next.is_some_and(|n| {
            n.is_system()
                && n.kind != "system_ephemeral"
                && day_of(n.create_at) == day_of(post.create_at)
                && !(pane == Pane::Channel && self.first_new_index() == Some(ix + 1))
        });
        let compact = compact || run_prev;
        let header = h_flex()
            .gap_2()
            .items_baseline()
            .child({
                let (entity, uid) = (entity.clone(), post.user_id.clone());
                div()
                    .id(key("name"))
                    .body_size()
                    .font_semibold()
                    .when(bot_name.is_none(), |el| {
                        el.cursor_pointer().hover(|s| s.underline()).on_click(move |ev, window, cx| {
                            let (uid, at) = (uid.clone(), ev.position());
                            entity.update(cx, |this, cx| this.open_profile(uid, at, window, cx));
                        })
                    })
                    .child(self.author_name(post))
            })
            .when(bot_name.is_none(), |el| el.children(self.status_emoji(&post.user_id, 16., cx)))
            .when(is_bot, |el| {
                el.child(
                    div()
                        .px_1()
                        .rounded(px(3.))
                        .bg(p.center_color.opacity(0.1))
                        .caption_size()
                        .font_semibold()
                        .text_color(p.muted())
                        .child("BOT"),
                )
            })
            .child(
                self.time_link(entity, pane, post, key("time"), format_time(post.create_at))
                    .caption_size()
                    .text_color(p.muted()),
            )
            .when(ephemeral, |el| {
                el.child(div().caption_size().italic().text_color(p.muted()).child(t!("post.only_visible_to_you")))
            })
            .when(post.is_pinned, |el| {
                el.child(
                    h_flex()
                        .gap_0p5()
                        .caption_size()
                        .text_color(p.link)
                        .child(Icon::new(IconName::Pin).size(px(12.)))
                        .child(t!("post.pinned")),
                )
            })
            .when(self.is_saved(&post.id), |el| {
                el.child(
                    h_flex()
                        .gap_0p5()
                        .caption_size()
                        .text_color(p.away)
                        .child(Icon::new(IconName::Bookmark).size(px(12.)))
                        .child(t!("post.saved")),
                )
            });

        let body: AnyElement = if post.message.trim().is_empty() {
            div().into_any_element()
        } else {
            div()
                .body_size()
                .child(
                    TextView::markdown(ElementId::Name(key("body")), view.md.clone())
                        .image_source(image_resolver(self.custom_emojis.clone(), self.external_images.clone()))
                        .plugin(self.tag_plugin(entity))
                        .plugin(self.diff_plugin())
                        .on_link_click({
                            let entity = entity.clone();
                            move |url, ev, window, cx| {
                                if is_right_click(ev) {
                                    cx.stop_propagation();
                                    let (url, at) = (url.to_string(), window.mouse_position());
                                    entity.update(cx, |this, cx| this.open_link_menu(url, at, window, cx));
                                } else if let Some(name) = url.strip_prefix(markdown::MENTION_SCHEME) {
                                    let (name, at) = (name.to_string(), window.mouse_position());
                                    entity.update(cx, |this, cx| this.open_profile_by_name(name, at, window, cx));
                                } else if let Some(tag) = url.strip_prefix(markdown::HASHTAG_SCHEME) {
                                    let terms = format!("#{tag}");
                                    entity.update(cx, |this, cx| this.search_for(terms, window, cx));
                                } else if !entity.update(cx, |this, cx| this.open_internal_link(url, window, cx)) {
                                    open_link(url, cx);
                                } else {
                                    cx.stop_propagation();
                                }
                            }
                        }),
                )
                .when(post.edit_at > 0, |el| {
                    el.child(div().caption_size().text_color(p.muted()).child(t!("post.edited")))
                })
                .into_any_element()
        };

        // Like the web client: a plain click on the text of a message opens its
        // thread. Links and tags keep the click for themselves, and a drag is
        // a text selection, not a click.
        let body = if pane == Pane::Channel && !post.is_system() && !being_edited && self.click_opens_thread() {
            let entity = entity.clone();
            let root = if post.root_id.is_empty() { post.id.clone() } else { post.root_id.clone() };
            div()
                .id(key("open"))
                .child(body)
                .on_click(move |event, window, cx| {
                    if let ClickEvent::Mouse(click) = event {
                        let moved = click.up.position - click.down.position;
                        if moved.x.abs() > px(4.) || moved.y.abs() > px(4.) {
                            return;
                        }
                    }
                    entity.update(cx, |this, cx| this.open_thread(root.clone(), window, cx));
                })
                .into_any_element()
        } else {
            body
        };

        // Inline threads: a lone reply shows, above itself, the message it
        // answers. That chip is where its stretch of the thread line starts,
        // so the line does not seem to come from the message just above.
        let reply_chip = lone_reply.then(|| {
            let label = match list.iter().map(|v| &v.post).find(|r| r.id == post.root_id) {
                Some(root) => {
                    let text = markdown::plain_text(&root.message);
                    let excerpt: String = text.lines().next().unwrap_or_default().chars().take(80).collect();
                    format!("↩ {} · {excerpt}", self.user_name(&root.user_id))
                }
                None => format!("↩ {}", t!("post.reply_to_thread")),
            };
            let (entity, root) = (entity.clone(), post.root_id.clone());
            div()
                .id(key("reply-to"))
                .absolute()
                .left(px(thread_line + 14.))
                .top(px(if lone_reply { THREAD_GAP } else { 0. } + 2.))
                .max_w(px(460.))
                .truncate()
                .px_1p5()
                .rounded(px(4.))
                .bg(p.link.opacity(0.13))
                .caption_size()
                .text_color(p.link)
                .cursor_pointer()
                .hover(|s| s.underline())
                .child(label)
                .on_click(move |_, window, cx| {
                    entity.update(cx, |this, cx| this.open_thread(root.clone(), window, cx));
                })
        });
        let thread_count = (thread_replies > 0).then(|| {
            let (entity, root) = (entity.clone(), post.id.clone());
            div()
                .id(key("thread-count"))
                .caption_size()
                .text_color(p.link)
                .cursor_pointer()
                .hover(|s| s.underline())
                .child(format!("↩ {thread_replies}"))
                .on_click(move |_, window, cx| {
                    entity.update(cx, |this, cx| this.open_thread(root.clone(), window, cx));
                })
        });
        // A message with replies shows how many, in its header.
        let header = header.children(thread_count);
        // The thread line starts under the avatar of the first message and
        // runs along the replies, which are indented just right of it. For a
        // lone reply it starts at the chip instead, through a small elbow.
        // A run of replies is a block of its own: it stands a little apart
        // from the messages around it (`THREAD_GAP`) on a faint panel.
        let inset = in_thread && post.is_reply();
        // What the user wrote themself, not what a webhook posted under their
        // account: it is set on a band of its own colour.
        let my_voice = mine && self.bot_identity(post).is_none();
        let run_end = inset && list.get(ix + 1).is_none_or(|v| v.post.root_id != post.root_id);
        let (gap_top, gap_bottom) = (if lone_reply { THREAD_GAP } else { 0. }, if run_end { THREAD_GAP } else { 0. });
        let line_color = p.link.opacity(0.85);
        let line = |top: f32, bottom: f32| {
            div().absolute().left(px(thread_line)).top(px(top)).bottom(px(bottom)).w(px(2.)).bg(line_color)
        };
        let next_in_thread = list.get(ix + 1).is_some_and(|v| v.post.root_id == post.id);
        let rail = if !in_thread {
            None
        } else if post.is_reply() {
            Some(line(if follows_thread { 0. } else { gap_top + 22. }, gap_bottom))
        } else if next_in_thread && !compact {
            Some(line(AVATAR + 20., 0.))
        } else {
            None
        };
        let elbow = lone_reply.then(|| {
            div()
                .absolute()
                .left(px(thread_line))
                .top(px(gap_top + 11.))
                .w(px(12.))
                .h(px(11.))
                .border_l_2()
                .border_t_2()
                .rounded_tl(px(6.))
                .border_color(line_color)
        });
        // In a thread, the row colours (mine, mention, edition, hover) start
        // at the line instead of running to the edge of the window.
        let tint = if being_edited {
            p.away.opacity(0.12)
        } else if highlighted {
            p.mention_highlight_bg.opacity(0.18)
        } else if my_voice {
            p.button_bg.opacity(0.09)
        } else {
            p.center_color.opacity(0.04)
        };
        let backdrop = inset.then(|| {
            div()
                .absolute()
                .left(px(thread_line + 2.))
                .right_0()
                // Under the chip, which stays outside the panel.
                .top(px(if lone_reply { gap_top + 26. } else { 0. }))
                .bottom(px(gap_bottom))
                .when(lone_reply, |el| el.rounded_tr(px(6.)))
                .when(run_end, |el| el.rounded_br(px(6.)))
                .bg(tint)
                .when(!highlighted && !being_edited, |el| el.group_hover(group.clone(), |s| s.bg(p.hover())))
        });

        // Réactions : cliquer sur une pastille ajoute ou retire la sienne.
        let reactions = group_reactions(&post.metadata.reactions, me);
        let reaction_row = h_flex()
            .gap_1()
            .mt_1()
            .flex_wrap()
            .children(reactions.into_iter().map(|(name, count, by_me)| {
                let entity = entity.clone();
                let (post_id, emoji_name) = (post.id.clone(), name.clone());
                h_flex()
                    .id(SharedString::from(format!("{prefix}-rc-{name}-{}", post.id)))
                    .h(px(24.))
                    .gap_1()
                    .px_2()
                    .rounded(px(4.))
                    .border_1()
                    .cursor_pointer()
                    .caption_size()
                    .font_semibold()
                    .when(by_me, |el| {
                        el.border_color(p.button_bg).bg(p.button_bg.opacity(0.08)).text_color(p.button_bg)
                    })
                    .when(!by_me, |el| {
                        el.border_color(transparent_black()).bg(p.center_color.opacity(0.08)).text_color(p.muted())
                    })
                    .hover(|s| s.border_color(p.center_color.opacity(0.24)))
                    .tooltip({
                        let tip: SharedString = self.who_reacted(post, &name).into();
                        move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                    })
                    .child(match self.custom_emojis.get(&name) {
                        Some(image) => img(image.clone()).size(px(16.)).into_any_element(),
                        None => emoji_face(&emoji::lookup(&name), 16.),
                    })
                    .child(count.to_string())
                    .on_click(move |_, _, cx| {
                        entity.update(cx, |this, _| this.toggle_reaction(post_id.clone(), emoji_name.clone()));
                    })
            }))
            // Une autre réaction : le sélecteur d'emojis.
            .child({
                let (entity, post_id) = (entity.clone(), post.id.clone());
                div()
                    .id(key("react-add"))
                    .h(px(24.))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(transparent_black())
                    .bg(p.center_color.opacity(0.06))
                    .text_color(p.muted())
                    .cursor_pointer()
                    .hover(|s| s.border_color(p.center_color.opacity(0.24)).text_color(p.center_color))
                    .child(Icon::new(IconName::FaceSlightlySmilingPlus).size(px(15.)))
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(SharedString::from(t!("post.add_reaction")))
                            .build(window, cx)
                    })
                    .on_click(move |_, window, cx| {
                        let target = PickerTarget::Reaction(post_id.clone());
                        entity.update(cx, |this, cx| this.open_emoji_picker(target, window, cx));
                    })
            });

        // Collapsed threads only: shown inline, a thread has its count in the header.
        let replies = (pane == Pane::Channel && self.crt && post.reply_count > 0).then(|| {
            let entity = entity.clone();
            let root = post.id.clone();
            let label = if post.reply_count == 1 {
                format!("↩ {}", t!("threads.replies.one"))
            } else {
                format!("↩ {}", t!("threads.replies.other", count = post.reply_count))
            };
            div()
                .id(key("replies"))
                .mt_1()
                .caption_size()
                .font_semibold()
                .text_color(p.link)
                .cursor_pointer()
                .hover(|s| s.underline())
                .child(label)
                .on_click(move |_, window, cx| {
                    entity.update(cx, |this, cx| this.open_thread(root.clone(), window, cx));
                })
        });

        // Envoyé mais pas encore confirmé (estompé), ou en échec (raison et actions).
        let outgoing = self.outgoing.iter().find(|o| o.pending_id == post.id);
        let sending = outgoing.is_some_and(|o| o.failed.is_none());
        let send_failure =
            outgoing.and_then(|o| o.failed.clone()).map(|err| self.render_send_failure(entity, &post.id, err));
        let toolbar = (!post.is_system() && outgoing.is_none()).then(|| {
            self.render_post_toolbar(entity, pane, post.id.clone(), mine, confirming, group.clone(), bot_block, cx)
        });

        // Colonne de gauche : avatar, ou heure au survol des messages groupés.
        let media_only = {
            let m = post.message.trim();
            m.is_empty()
                || (!m.contains(char::is_whitespace) && (m.starts_with("http://") || m.starts_with("https://")))
        };
        let left = div().w(px(AVATAR)).flex_none().map(|el| {
            if compact && (media_only || bot_block) {
                el
            } else if compact {
                el.pt(px(3.))
                    .caption_size()
                    .text_color(p.muted())
                    .invisible()
                    .group_hover(group.clone(), |s| s.visible())
                    .child(self.time_link(entity, pane, post, key("htime"), format_hour(post.create_at)))
            } else {
                let (entity, uid) = (entity.clone(), post.user_id.clone());
                // A webhook's icon is not a person: there is no profile behind it.
                let person = rich::webhook_icon(post).is_none();
                // A notification is one line high and its icon no taller: otherwise the
                // first of a run stands further from the next than the others do.
                let size = if bot_block { BOT_LINE + 2. } else { AVATAR };
                el.map(|el| if bot_block { el.flex().justify_center() } else { el.pt(px(2.)) }).child(
                    div().id(key("av")).child(self.post_avatar(post, size, p.center_bg)).when(person, |el| {
                        el.cursor_pointer().on_click(move |ev, window, cx| {
                            let (uid, at) = (uid.clone(), ev.position());
                            entity.update(cx, |this, cx| this.open_profile(uid, at, window, cx));
                        })
                    }),
                )
            }
        });

        // Lecteur d'écran : « Auteur, 14:32 : texte ».
        let spoken: String = format!(
            "{}, {} : {}",
            self.user_name(&post.user_id),
            format_time(post.create_at),
            markdown::plain_text(&post.message)
        )
        .chars()
        .take(400)
        .collect();
        let row = h_flex()
            .id(SharedString::from(format!("{prefix}-post-{}", post.id)))
            .role(Role::Article)
            .aria_label(spoken)
            .group(group)
            .relative()
            .items_start()
            .gap_3()
            .w_full()
            .px(px(gutter))
            .when(inset, |el| el.pl(px(thread_line + 14.)))
            .children(backdrop)
            .children(rail)
            .children(elbow)
            .children(reply_chip)
            .map(|el| match (bot_block, run_prev) {
                (true, true) => el,
                (true, false) => el.pt_2(),
                (false, _) if !compact => el.pt_3(),
                _ => el,
            })
            // Room for the chip that names the message a lone reply answers.
            .when(lone_reply, |el| el.pt(px(gap_top + 30.)))
            .when(!(bot_block && (run_next || then_system)), |el| el.pb_1())
            .when(run_end, |el| el.pb(px(gap_bottom + 6.)))
            .when(my_voice && !highlighted && !inset, |el| el.bg(p.button_bg.opacity(0.05)))
            .when(highlighted && !inset, |el| el.bg(p.mention_highlight_bg.opacity(0.18)))
            .when(being_edited && !inset, |el| el.bg(p.away.opacity(0.12)))
            .when(!highlighted && !being_edited && !inset, |el| el.hover(|s| s.bg(p.hover())))
            .when(sending, |el| el.opacity(0.55))
            // A right click anywhere on the message opens its menu, when the
            // button is released: a link or an image under the pointer has
            // answered first, with a menu of its own.
            .when(outgoing.is_none(), |el| {
                let (entity, id) = (entity.clone(), post.id.clone());
                el.on_aux_click(move |ev, window, cx| {
                    if is_right_click(ev) {
                        cx.stop_propagation();
                        let at = window.mouse_position();
                        entity.update(cx, |this, cx| this.open_post_menu(pane, id.clone(), at, window, cx));
                    }
                })
            })
            .child(left)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .when(!compact && !bot_block, |el| el.child(header))
                    .child({
                        let inner = v_flex()
                            .child(body)
                            .children(send_failure)
                            .children(self.render_rich(entity, post, &key("rich"), &p))
                            .when(!post.metadata.files.is_empty(), |el| {
                                el.child(self.render_files(entity, &post.metadata.files, &key("files"), &p))
                            });
                        // (bot déplié) : contenu entier, sans réduction de hauteur.
                        let (inner, content_full) = if bot_block {
                            (div().into_any_element(), inner.into_any_element())
                        } else {
                            (inner.into_any_element(), div().into_any_element())
                        };
                        let inner = if condensed && !bot_block {
                            div()
                                .relative()
                                .max_h(px(BOT_MAX_HEIGHT))
                                .overflow_hidden()
                                .child(inner)
                                .child(div().absolute().left_0().right_0().bottom_0().h(px(30.)).bg(linear_gradient(
                                    180.,
                                    linear_color_stop(p.center_bg.opacity(0.), 0.),
                                    linear_color_stop(p.center_bg, 1.),
                                )))
                                .into_any_element()
                        } else {
                            inner
                        };
                        let more = (long_bot && !bot_block).then(|| {
                            let (entity, id) = (entity.clone(), post.id.clone());
                            {
                                h_flex()
                                    .id(key("bot-more"))
                                    .gap_1()
                                    .mt_0p5()
                                    .caption_size()
                                    .font_semibold()
                                    .text_color(p.link)
                                    .cursor_pointer()
                                    .hover(|s| s.underline())
                                    .child(
                                        Icon::new(if condensed {
                                            IconName::ChevronDown
                                        } else {
                                            IconName::ChevronRight
                                        })
                                        .size(px(12.)),
                                    )
                                    .child(if condensed { t!("post.show_more") } else { t!("post.show_less") })
                                    .on_click(move |_, _, cx| {
                                        let id = id.clone();
                                        entity.update(cx, |this, cx| this.toggle_bot_post(id, cx));
                                    })
                            }
                        });
                        if bot_block {
                            // Une ligne par notification (couleur, résumé, heure) ; un clic
                            // (hors liens) déplie ou replie, le chevron restant à droite.
                            let (summary, color) = bot_summary(post);
                            // Tout tient dans le résumé : rien à déplier.
                            let expandable = bot_expandable(post, &summary, self.line_chars(pane));
                            let expanded = expandable && self.expanded_bots.contains(&post.id);
                            // Colours guessed from the wording only suit code-host
                            // notifications: elsewhere "closed" or "review" is plain prose.
                            let code_host = self
                                .users
                                .get(&post.user_id)
                                .is_some_and(|u| matches!(u.username.as_str(), "github" | "gitlab"));
                            let bar = color
                                .as_deref()
                                .and_then(rich::attachment_color)
                                .and_then(crate::theme::parse_color)
                                .or_else(|| if code_host { notification_color(&post.message) } else { None });
                            let (entity, id) = (entity.clone(), post.id.clone());
                            // The time sits right after the title; the chevron stays at the far right.
                            // The title box gets the width of its text, measured here: left to size
                            // itself, the Markdown view keeps the width of an earlier, narrower layout.
                            // A title longer than the line still shrinks to it.
                            let title_width = if expanded {
                                0.
                            } else {
                                // Inline code is set in another font, with padding: a few pixels each.
                                let code_spans = summary.matches('`').count() / 2;
                                (text_width(&markdown::plain_text(&summary), fonts::SECONDARY, cx) + 2.).ceil()
                                    + 10. * code_spans as f32
                            };
                            // Title and time share a line of the same height; the time, set
                            // smaller, is moved down by the difference of their baselines in it.
                            // A notification is quieter than a message: its line is set smaller.
                            let (title_size, time_size, line_height) =
                                (px(fonts::SECONDARY), px(fonts::CAPTION), px(20.));
                            let system = cx.text_system();
                            let ui_font = system.resolve_font(&font(cx.theme().font_family.clone()));
                            let drop = system.baseline_offset(ui_font, title_size, line_height)
                                - system.baseline_offset(ui_font, time_size, line_height);
                            let time = div()
                                .flex_none()
                                .relative()
                                .top(drop)
                                .h(line_height)
                                .line_height(line_height)
                                .text_size(time_size)
                                .text_color(p.muted())
                                .child(format_hour(post.create_at));
                            let chevron = div().flex_none().w(px(13.)).text_color(p.muted()).when(expandable, |d| {
                                d.child(
                                    Icon::new(if expanded { IconName::ChevronUp } else { IconName::ChevronDown })
                                        .size(px(13.)),
                                )
                            });
                            let bar =
                                div().flex_none().w(px(3.)).h(px(14.)).rounded(px(2.)).bg(bar.unwrap_or(p.muted()));
                            // An issue or pull request event shows its title alone, without link
                            // colours: what happened is a small label before it, and the repository,
                            // the author and the time follow as metadata.
                            let event = if expanded { None } else { rich::code_event(&post.message) };
                            let line = match event {
                                Some(event) => {
                                    let small = |text: String| {
                                        div()
                                            .flex_none()
                                            .relative()
                                            .top(drop)
                                            .h(line_height)
                                            .line_height(line_height)
                                            .text_size(time_size)
                                            .text_color(p.muted())
                                            .child(text)
                                    };
                                    // The labels share a column as wide as the widest of them:
                                    // the titles line up from one notification to the next.
                                    let label = small(code_event_label(event.kind)).w(px(code_event_label_width(cx)));
                                    let meta =
                                        format!("{} · {} · {}", event.repo, event.author, format_hour(post.create_at));
                                    let url = event.url;
                                    h_flex()
                                        .gap_2()
                                        .h(px(BOT_LINE))
                                        .child(bar)
                                        .child(label)
                                        .child(
                                            div()
                                                .id(key("bot-title"))
                                                .min_w_0()
                                                .h(line_height)
                                                .line_height(line_height)
                                                .truncate()
                                                .text_size(title_size)
                                                .text_color(p.center_color.opacity(0.82))
                                                .cursor_pointer()
                                                .hover(|s| s.underline())
                                                .child(event.title)
                                                .on_click(move |_, _, cx| open_link(&url, cx)),
                                        )
                                        .child(small(meta))
                                        .child(div().flex_1())
                                        .child(chevron)
                                }
                                // Dépliée : le résumé laisse la place au contenu (sinon il se répète).
                                None => h_flex()
                                    .gap_2()
                                    .h(px(BOT_LINE))
                                    .child(bar)
                                    .child(
                                        div()
                                            .w(px(title_width))
                                            .min_w_0()
                                            .h(line_height)
                                            .line_height(line_height)
                                            .overflow_hidden()
                                            .text_size(title_size)
                                            .when(!expanded, |d| {
                                                d.child(
                                                    TextView::markdown(
                                                        key("bot-sum"),
                                                        markdown::prepare_for(&summary, &[], Some(&post.channel_id)),
                                                    )
                                                    .selectable(false)
                                                    .max_lines(1)
                                                    .on_link_click(external_link_click(entity.clone())),
                                                )
                                            }),
                                    )
                                    .child(time)
                                    .child(div().flex_1())
                                    .child(chevron),
                            };
                            // Au repos : rien qu'une ligne ; au survol, un fond et une bordure.
                            v_flex()
                                .id(key("bot-line"))
                                .ml(-px(10.))
                                .pl(px(9.))
                                .pr_3()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(transparent_black())
                                .when(expanded, |d| d.bg(p.center_color.opacity(0.03)).border_color(p.border()))
                                .when(expandable, |d| {
                                    d.cursor_pointer()
                                        .hover(|d| d.bg(p.center_color.opacity(0.04)).border_color(p.border()))
                                })
                                .child(line)
                                .when(expanded, |d| {
                                    d.child(div().mt(-px(26.)).pl(px(11.)).pr(px(70.)).pb_2().child(content_full))
                                })
                                .on_click(move |_, _, cx| {
                                    if expandable {
                                        let id = id.clone();
                                        entity.update(cx, |this, cx| this.toggle_bot_post(id, cx));
                                    }
                                })
                                .into_any_element()
                        } else {
                            v_flex().child(inner).children(more).into_any_element()
                        }
                    })
                    .when(!post.metadata.reactions.is_empty(), |el| el.child(reaction_row))
                    .children(self.out_of_channel_action(post, entity))
                    .children(replies),
            )
            .children(toolbar);

        separated(row.into_any_element())
    }

    /// A system message: a light line in the manner of a notification, with
    /// neither avatar nor name. `follows`: it comes right after another one.
    fn render_system_line(&self, post: &Post, prefix: &str, follows: bool, gutter: f32) -> AnyElement {
        let p = self.palette;
        let text = markdown::plain_text(&post.message);
        h_flex()
            .id(SharedString::from(format!("{prefix}-post-{}", post.id)))
            .role(Role::Article)
            .aria_label(format!("{}, {}", text, format_time(post.create_at)))
            .w_full()
            .items_start()
            .gap_3()
            .px(px(gutter))
            .when(!follows, |el| el.pt_2())
            // The column of the avatars stays empty.
            .child(div().w(px(AVATAR)).flex_none())
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(BOT_LINE))
                    .py_1()
                    .gap_2()
                    .child(div().flex_none().w(px(3.)).h(px(14.)).rounded(px(2.)).bg(p.muted().opacity(0.45)))
                    .child(div().min_w_0().secondary_size().text_color(p.muted()).child(text))
                    .child(
                        div()
                            .flex_none()
                            .caption_size()
                            .text_color(p.muted().opacity(0.75))
                            .child(format_hour(post.create_at)),
                    ),
            )
            .into_any_element()
    }

    /// Characters of a notification line that fit in the actual width of the
    /// message column.
    fn line_chars(&self, pane: Pane) -> usize {
        let column = self.column_width(pane);
        // Margins, avatar, colour bar, time and chevron; then the mean width of
        // a character at the size of the line.
        ((column - 160.).max(100.) / (fonts::SECONDARY * 0.52)) as usize
    }

    /// Actual width of the message column of a pane.
    fn column_width(&self, pane: Pane) -> f32 {
        let w = self.viewport_w;
        match pane {
            Pane::Thread => self.right_panel_width(),
            Pane::Channel => {
                let sidebar = if w < super::NARROW_SIDEBAR { 0. } else { self.settings.sidebar_width + TEAM_BAR_WIDTH };
                let right = if w < super::NARROW_PANELS {
                    0.
                } else if self.thread.is_some() || self.side.is_some() {
                    self.right_panel_width()
                } else if self.settings.show_members && !self.in_direct_message() {
                    240.
                } else {
                    0.
                };
                w - sidebar - right
            }
        }
    }

    /// Barre d'actions affichée au survol d'un message.
    #[allow(clippy::too_many_arguments)]
    fn render_post_toolbar(
        &self,
        entity: &Entity<Self>,
        pane: Pane,
        post_id: String,
        mine: bool,
        confirming: bool,
        group: SharedString,
        bot_line: bool,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let id = |what: &str| SharedString::from(format!("{pane:?}-{what}-{post_id}"));

        // Dans la zone du message (et non au-dessus) : en allant vers la barre,
        // la souris reste sur le message et la barre ne saute pas ailleurs.
        // Sur une notification de bot (une ligne), la barre laisse voir l'heure et le chevron.
        let mut bar = h_flex()
            .absolute()
            .top(px(if bot_line { 1. } else { 4. }))
            .right(px(if bot_line { 120. } else { 20. }))
            .gap_0p5()
            .p_0p5()
            .rounded(px(4.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_md();
        if !confirming {
            bar = bar.invisible().group_hover(group, |s| s.visible());
        }

        if confirming {
            let (e1, e2, pid) = (entity.clone(), entity.clone(), post_id.clone());
            return bar
                .child(div().px_2().caption_size().child(t!("post_menu.delete_confirm")))
                .child(
                    Button::new(id("del-yes"))
                        .label(t!("common.delete"))
                        .xsmall()
                        .danger()
                        .on_click(move |_, _, cx| e1.update(cx, |this, cx| this.delete_post(pid.clone(), cx))),
                )
                .child(Button::new(id("del-no")).label(t!("common.cancel")).xsmall().ghost().on_click(
                    move |_, _, cx| {
                        e2.update(cx, |this, cx| {
                            this.confirm_delete = None;
                            cx.notify();
                        })
                    },
                ));
        }

        for name in self.quick_reactions() {
            let (entity, pid) = (entity.clone(), post_id.clone());
            let face = match self.custom_emojis.get(&name) {
                Some(image) => img(image.clone()).size(px(14.)).into_any_element(),
                None => emoji_face(&emoji::lookup(&name), 14.),
            };
            bar = bar.child(
                Button::new(id(&format!("qr-{name}")))
                    .child(face)
                    .xsmall()
                    .ghost()
                    .tooltip(format!(":{name}:"))
                    .on_click(move |_, _, cx| {
                        entity.update(cx, |this, _| this.toggle_reaction(pid.clone(), name.clone()));
                    }),
            );
        }
        {
            let (entity, pid) = (entity.clone(), post_id.clone());
            bar = bar.child(
                Button::new(id("react"))
                    .icon(Icon::new(IconName::FaceSlightlySmilingPlus).size(px(16.)))
                    .xsmall()
                    .ghost()
                    .accessibility_label(t!("post.add_reaction"))
                    .tooltip(t!("post.add_reaction"))
                    .on_click(move |_, window, cx| {
                        entity.update(cx, |this, cx| {
                            this.open_emoji_picker(PickerTarget::Reaction(pid.clone()), window, cx)
                        })
                    }),
            );
        }
        bar = bar.child(div().w(px(1.)).h(px(18.)).mx_1().bg(theme.border));
        if pane == Pane::Channel {
            let (entity, pid) = (entity.clone(), post_id.clone());
            bar = bar.child(
                Button::new(id("reply"))
                    .icon(Icon::new(IconName::Reply).size(px(16.)))
                    .xsmall()
                    .ghost()
                    .accessibility_label(t!("post.reply_in_thread"))
                    .tooltip(t!("post.reply_in_thread"))
                    .on_click(move |_, window, cx| {
                        entity.update(cx, |this, cx| this.open_thread(pid.clone(), window, cx))
                    }),
            );
        }

        // Toutes les options dans « ⋯ ».
        bar.child(
            Button::new(id("more"))
                .icon(Icon::new(IconName::Ellipsis).size(px(16.)))
                .xsmall()
                .ghost()
                .accessibility_label(t!("post.more_actions"))
                .tooltip(t!("post.more_actions"))
                .dropdown_menu_with_anchor(Anchor::TopRight, self.post_menu(entity, pane, &post_id, mine)),
        )
    }

    /// The menu of a message: behind its "more" button, and under a right
    /// click on the message.
    pub(super) fn post_menu(
        &self,
        entity: &Entity<Self>,
        pane: Pane,
        post_id: &str,
        mine: bool,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static + use<> {
        let saved = self.is_saved(post_id);
        let pinned = self.find_post(post_id).is_some_and(|p| p.is_pinned);
        let root = self.find_post(post_id).map(|p| if p.root_id.is_empty() { p.id.clone() } else { p.root_id.clone() });
        let following = root.as_deref().is_some_and(|r| self.is_following(r));
        let crt = self.crt;
        let (entity, pid) = (entity.clone(), post_id.to_string());
        move |menu, _, _| {
            let item =
                |label: &str, icon: IconName, f: fn(&mut ChatApp, String, &mut Window, &mut Context<ChatApp>)| {
                    let (entity, pid) = (entity.clone(), pid.clone());
                    PopupMenuItem::new(label.to_string())
                        .icon(Icon::new(icon))
                        .on_click(move |_, window, cx| entity.update(cx, |this, cx| f(this, pid.clone(), window, cx)))
                };
            let mut menu = menu.min_w(px(230.));
            if pane == Pane::Channel {
                menu = menu.item(item(&t!("post_menu.reply"), IconName::Reply, |this, id, window, cx| {
                    this.open_thread(id, window, cx)
                }));
            }
            menu = menu
                .item(item(&t!("post_menu.mark_unread"), IconName::MailOpen, |this, id, _, cx| {
                    this.mark_unread_from(id, cx)
                }))
                .item(item(
                    &if saved { t!("post_menu.unsave") } else { t!("post_menu.save") },
                    IconName::Bookmark,
                    |this, id, _, cx| this.toggle_saved(id, cx),
                ))
                .item(item(
                    &if pinned { t!("post_menu.unpin") } else { t!("post_menu.pin") },
                    IconName::Pin,
                    |this, id, _, _| this.toggle_pinned(id),
                ));
            if crt {
                menu = menu.item(item(
                    &if following { t!("post_menu.unfollow") } else { t!("post_menu.follow") },
                    if following { IconName::BellOff } else { IconName::Bell },
                    |this, id, _, cx| this.toggle_follow(id, cx),
                ));
            }
            let remind = |label: &str, minutes: Option<i64>| {
                let (entity, pid) = (entity.clone(), pid.clone());
                PopupMenuItem::new(label.to_string())
                    .icon(Icon::new(IconName::Clock))
                    .on_click(move |_, _, cx| entity.update(cx, |this, _| this.remind(pid.clone(), minutes)))
            };
            menu = menu
                .separator()
                .label(t!("post_menu.remind"))
                .item(remind(&t!("post_menu.remind_30m"), Some(30)))
                .item(remind(&t!("post_menu.remind_1h"), Some(60)))
                .item(remind(&t!("post_menu.remind_2h"), Some(120)))
                .item(remind(&t!("post_menu.remind_tomorrow"), None))
                .separator()
                .item(item(&t!("post_menu.copy_link"), IconName::Link, |this, id, _, cx| this.copy_post_link(&id, cx)))
                .item(item(&t!("post_menu.copy_text"), IconName::Copy, |this, id, _, cx| this.copy_post_text(&id, cx)))
                .item(item(&t!("post_menu.forward"), IconName::Forward, |this, id, window, cx| {
                    this.open_forward(id, window, cx)
                }));
            if mine {
                let (e, id) = (entity.clone(), pid.clone());
                menu = menu
                    .separator()
                    .item(PopupMenuItem::new(t!("post_menu.edit")).icon(Icon::new(IconName::Pencil)).on_click(
                        move |_, window, cx| e.update(cx, |this, cx| this.start_edit(pane, id.clone(), window, cx)),
                    ))
                    .item(item(&t!("common.delete"), IconName::Trash, |this, id, _, cx| {
                        this.confirm_delete = Some(id);
                        cx.notify();
                    }));
            }
            menu
        }
    }

    /// Zone de saisie encadrée, bouton Envoyer, bandeau de modification
    /// et indicateur « en train d'écrire ».
    fn render_composer(&self, pane: Pane, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let state = self.composer_for(pane);
        let editing = self.editing.as_ref().is_some_and(|(e, _)| *e == pane);
        let typing = match (pane, &self.channel_id, &self.thread) {
            (Pane::Channel, Some(ch), _) => self.typing_label(ch, ""),
            (Pane::Thread, Some(ch), Some(t)) => self.typing_label(ch, &t.root_id),
            _ => None,
        };

        let popup = self.render_autocomplete(pane, cx);
        let previewing = self.preview.contains(&pane);
        let text = state.read(cx).value().to_string();
        let format_button = |format: Format, icon: IconName, cx: &mut Context<Self>| {
            Button::new(SharedString::from(format!("fmt-{pane:?}-{format:?}")))
                .icon(Icon::new(icon))
                .ghost()
                .small()
                .tooltip(format.label())
                .on_click(cx.listener(move |this, _, window, cx| this.format(pane, format, window, cx)))
        };
        let divider = || div().w(px(1.)).h(px(18.)).mx_1().bg(p.border());
        let show_formatting = self.settings.show_formatting;
        let format_bar = show_formatting.then(|| {
            h_flex()
                .px_2()
                .py_1()
                .gap_1()
                .child(format_button(Format::Bold, IconName::Bold, cx))
                .child(format_button(Format::Italic, IconName::Italic, cx))
                .child(format_button(Format::Strike, IconName::Strikethrough, cx))
                .child(divider())
                .child(format_button(Format::Heading, IconName::Heading, cx))
                .child(format_button(Format::Link, IconName::Link, cx))
                .child(format_button(Format::Code, IconName::Code, cx))
                .child(format_button(Format::CodeBlock, IconName::SquareCode, cx))
                .child(divider())
                .child(format_button(Format::Quote, IconName::TextQuote, cx))
                .child(format_button(Format::Bullet, IconName::List, cx))
                .child(format_button(Format::Numbered, IconName::ListOrdered, cx))
        });
        let entity = cx.entity();
        let has_content = !text.trim().is_empty() || self.attachments.iter().any(|a| a.pane == pane);
        // « + » : ce qui sert moins souvent, rangé dans un menu.
        let plus = Button::new(SharedString::from(format!("plus-{pane:?}")))
            .icon(Icon::new(IconName::Plus))
            .ghost()
            .small()
            .accessibility_label(t!("composer.more"))
            .tooltip(t!("composer.more"))
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                let action =
                    |label: SharedString,
                     icon: IconName,
                     f: fn(&mut ChatApp, Pane, &mut Window, &mut Context<ChatApp>)| {
                        let entity = entity.clone();
                        PopupMenuItem::new(label)
                            .icon(Icon::new(icon))
                            .on_click(move |_, window, cx| entity.update(cx, |this, cx| f(this, pane, window, cx)))
                    };
                menu.min_w(px(240.))
                    .item(action(t!("composer.attach_menu").into(), IconName::Paperclip, |this, pane, window, cx| {
                        this.pick_files(pane, window, cx)
                    }))
                    .item(action(t!("composer.mention").into(), IconName::AtSign, |this, pane, window, cx| {
                        this.composer_for(pane).update(cx, |s, cx| {
                            s.focus(window, cx);
                            s.insert("@", window, cx);
                        });
                    }))
                    .separator()
                    .item(
                        action(t!("composer.formatting_bar").into(), IconName::Type, |this, _, _, cx| {
                            this.toggle_formatting(cx)
                        })
                        .checked(show_formatting),
                    )
                    .item(
                        action(t!("composer.preview").into(), IconName::Eye, |this, pane, window, cx| {
                            this.toggle_preview(pane, window, cx)
                        })
                        .checked(previewing),
                    )
                    .item(action(t!("markdown_help.tooltip").into(), IconName::CircleQuestionMark, |this, _, _, cx| {
                        this.open_markdown_help(cx)
                    }))
            });
        let emoji_button =
            Button::new(SharedString::from(format!("emoji-{pane:?}")))
                .icon(Icon::new(IconName::FaceSlightlySmiling))
                .ghost()
                .small()
                .accessibility_label(t!("composer.insert_emoji"))
                .tooltip(t!("composer.insert_emoji"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_emoji_picker(PickerTarget::Composer(pane), window, cx)
                }));
        let char_count = {
            let (count, max) = (text.chars().count(), self.max_post_size());
            (count * 10 > max * 9).then(|| {
                div()
                    .px_1()
                    .caption_size()
                    .when(count > max, |el| el.text_color(p.error).font_semibold())
                    .when(count <= max, |el| el.text_color(p.muted()))
                    .child(t!("composer.char_count", count = count, max = max))
            })
        };
        // Envoyer : rond, discret tant qu'il n'y a rien, coloré ensuite.
        let send_tip: SharedString =
            if editing { t!("composer.save_tooltip") } else { t!("composer.send_tooltip") }.into();
        // What acts in a conversation wears the channel's colour.
        let accent = self.channel_hue().map(|hue| hsla(hue, 0.62, 0.46, 1.)).unwrap_or(p.button_bg);
        let send = div()
            .id(SharedString::from(format!("send-{pane:?}")))
            .role(Role::Button)
            .aria_label(send_tip.clone())
            .flex_none()
            .size(px(30.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .map(|el| {
                if has_content {
                    el.bg(accent).text_color(white()).cursor_pointer().hover(|s| s.opacity(0.88))
                } else {
                    el.bg(p.center_color.opacity(0.07)).text_color(p.muted())
                }
            })
            .child(Icon::new(if editing { IconName::Check } else { IconName::ArrowUp }).size(px(16.)))
            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(send_tip.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, window, cx| this.send_from(pane, window, cx)));
        // Boutons de la ligne : centrés sur la première ligne de texte (au
        // repos, tout est aligné ; quand le texte grandit, ils restent en bas).
        let slot = |el: AnyElement| div().flex_none().h(px(COMPOSER_LINE)).flex().items_center().child(el);
        // Texte sélectionné : la mise en forme au-dessus de la zone.
        let selection_bar = (self.composer_selection.contains(&pane) && !show_formatting && !previewing).then(|| {
            h_flex()
                .id(SharedString::from(format!("selection-bar-{pane:?}")))
                .occlude()
                .absolute()
                .bottom_full()
                .left(px(56.))
                .mb_0p5()
                .p_0p5()
                .gap_0p5()
                .rounded(px(8.))
                .border_1()
                .border_color(p.border())
                .bg(p.center_bg)
                .shadow_md()
                .child(format_button(Format::Bold, IconName::Bold, cx))
                .child(format_button(Format::Italic, IconName::Italic, cx))
                .child(format_button(Format::Strike, IconName::Strikethrough, cx))
                .child(format_button(Format::Link, IconName::Link, cx))
                .child(format_button(Format::Code, IconName::Code, cx))
                .child(format_button(Format::Quote, IconName::TextQuote, cx))
        });
        let input: AnyElement = if previewing {
            let prepared = markdown::prepare(&text);
            div()
                .px_3()
                .pt_2()
                .pb_1()
                .min_h(px(44.))
                .body_size()
                .child(if text.trim().is_empty() {
                    div().text_color(p.muted()).child(t!("composer.nothing_to_preview")).into_any_element()
                } else {
                    TextView::markdown(SharedString::from(format!("preview-text-{pane:?}")), prepared)
                        .plugin(self.diff_plugin())
                        .into_any_element()
                })
                .into_any_element()
        } else {
            Textarea::new(&state).appearance(false).into_any_element()
        };

        v_flex()
            .id(SharedString::from(format!("composer-{pane:?}")))
            .relative()
            .flex_none()
            .pb_1()
            // Raccourcis de mise en forme (non utilisés par la zone de saisie).
            .capture_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                let k = &ev.keystroke;
                let m = &k.modifiers;
                let format = match (m.secondary(cx), m.shift, m.alt, k.key.as_str()) {
                    (true, false, false, "b") => Some(Format::Bold),
                    (true, false, false, "i") => Some(Format::Italic),
                    (true, true, false, "x") => Some(Format::Strike),
                    (true, false, true, "k") => Some(Format::Link),
                    (true, false, true, "c") => Some(Format::Code),
                    // Alt+Entrée va à la ligne, comme dans le client web.
                    (false, false, true, "enter") => {
                        this.composer_for(pane).update(cx, |s, cx| s.insert("\n", window, cx));
                        cx.stop_propagation();
                        return;
                    }
                    _ => None,
                };
                if let Some(format) = format {
                    this.format(pane, format, window, cx);
                    cx.stop_propagation();
                }
            }))
            // Avant la zone de saisie (phase de capture) : quand des propositions
            // sont affichées, ↑ ↓ Entrée Tab Échap servent à les parcourir.
            .capture_action(cx.listener(move |this, _: &MoveUp, window, cx| this.ac_action(pane, "up", window, cx)))
            .capture_action(cx.listener(move |this, _: &Paste, window, cx| {
                if this.paste_link_on_selection(pane, window, cx) || this.paste_attachments(pane, cx) {
                    cx.stop_propagation();
                }
            }))
            // Linux: a middle click pastes the primary selection.
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    if let Some(text) = primary_text(cx) {
                        this.composer_for(pane).update(cx, |state, cx| {
                            state.focus(window, cx);
                            state.insert(text, window, cx);
                        });
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(cx.listener(move |this, _: &MoveDown, window, cx| this.ac_action(pane, "down", window, cx)))
            .capture_action(cx.listener(move |this, _: &Enter, window, cx| this.ac_action(pane, "enter", window, cx)))
            .capture_action(
                cx.listener(move |this, _: &IndentInline, window, cx| this.ac_action(pane, "tab", window, cx)),
            )
            .capture_action(cx.listener(move |this, _: &Escape, window, cx| this.ac_action(pane, "escape", window, cx)))
            .children(popup)
            .children(selection_bar)
            .children(self.render_spelling(pane, cx))
            .child(
                v_flex()
                    .border_t_1()
                    .border_color(if self.composer_focused == Some(pane) { accent.opacity(0.8) } else { p.border() })
                    .px(px(self.gutter(pane) - 8.))
                    .pt_2()
                    .when(editing, |el| {
                        el.child(
                            h_flex()
                                .gap_2()
                                .px_3()
                                .py_1p5()
                                .rounded(px(8.))
                                .bg(p.away.opacity(0.16))
                                .caption_size()
                                .child(div().flex_1().font_semibold().child(t!("composer.editing_message")))
                                .child(
                                    Button::new(SharedString::from(format!("cancel-edit-{pane:?}")))
                                        .icon(Icon::new(IconName::X))
                                        .xsmall()
                                        .ghost()
                                        .accessibility_label(t!("composer.cancel_edit"))
                                        .tooltip(t!("composer.cancel_edit"))
                                        .on_click(cx.listener(|this, _, window, cx| this.cancel_edit(window, cx))),
                                ),
                        )
                    })
                    .children(self.render_attachments(pane, cx))
                    .children(format_bar)
                    .child(
                        h_flex()
                            .items_end()
                            .gap_1()
                            .px_1p5()
                            .py_1()
                            .child(slot(plus.into_any_element()))
                            .child(div().flex_1().min_w_0().child(input))
                            .children(char_count.map(|c| slot(c.into_any_element())))
                            .child(slot(emoji_button.into_any_element()))
                            .child(slot(send.into_any_element())),
                    ),
            )
            .child(
                div()
                    .h(px(18.))
                    .px(px(self.gutter(pane)))
                    .pt_0p5()
                    .caption_size()
                    .line_height(px(16.))
                    .italic()
                    .text_color(p.muted())
                    .children(typing),
            )
    }

    /// Image externe déjà chargée, dans une boîte de taille fixe (en attendant :
    /// boîte vide de la même taille, pour que la ligne ne saute pas).
    fn external_image(&self, url: &str, w: f32, h: f32, p: &Palette) -> AnyElement {
        match self.external_images.get(url) {
            Some(image) => img(image.clone())
                .id(SharedString::from(format!("external-{url}")))
                .w(px(w))
                .h(px(h))
                .object_fit(ObjectFit::Contain)
                .rounded(px(4.))
                .into_any_element(),
            None => div().w(px(w)).h(px(h)).rounded(px(4.)).bg(p.center_color.opacity(0.05)).into_any_element(),
        }
    }

    /// Pièces jointes des intégrations et aperçus de liens d'un message.
    fn render_rich(&self, entity: &Entity<Self>, post: &Post, key: &SharedString, p: &Palette) -> Vec<AnyElement> {
        let p = *p;
        let mut out = Vec::new();
        let open = |url: String| move |_: &ClickEvent, _: &mut Window, cx: &mut App| open_link(&url, cx);
        let link_click = || {
            let external = external_link_click(entity.clone());
            move |url: &SharedString, ev: &ClickEvent, window: &mut Window, cx: &mut App| {
                if !url.starts_with(markdown::MENTION_SCHEME) {
                    external(url, ev, window, cx);
                }
            }
        };

        for (i, a) in rich::attachments(post).into_iter().enumerate() {
            let id = |what: &str| SharedString::from(format!("{key}-a{i}-{what}"));
            let bar = rich::attachment_color(&a.color).and_then(crate::theme::parse_color).unwrap_or(p.border());

            let mut card = v_flex().flex_1().min_w_0().px_3().py_2().gap_1();
            if !a.author_name.is_empty() {
                card =
                    card.child(div().caption_size().font_semibold().text_color(p.muted()).child(a.author_name.clone()));
            }
            if !a.title.is_empty() {
                let title = div().id(id("title")).font_semibold().child(a.title.clone());
                card = card.child(if a.title_link.is_empty() {
                    title.into_any_element()
                } else {
                    title
                        .text_color(p.link)
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .on_click(open(a.title_link.clone()))
                        .into_any_element()
                });
            }
            if !a.text.is_empty() {
                card = card.child(
                    div().body_size().child(
                        TextView::markdown(ElementId::Name(id("text")), markdown::prepare(&a.text))
                            .plugin(self.diff_plugin())
                            .on_link_click(link_click()),
                    ),
                );
            }
            // Champs : les « courts » vont par deux sur une ligne.
            let mut fields = v_flex().gap_1();
            let mut pending_short: Option<rich::Field> = None;
            let field = |f: &rich::Field| {
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().caption_size().font_semibold().child(f.title.clone()))
                    .child(div().secondary_size().child(emoji::replace_shortcodes(&f.value)))
            };
            for f in &a.fields {
                match (f.short, pending_short.take()) {
                    (true, None) => pending_short = Some(f.clone()),
                    (true, Some(prev)) => fields = fields.child(h_flex().gap_4().child(field(&prev)).child(field(f))),
                    (false, prev) => {
                        if let Some(prev) = prev {
                            fields = fields.child(h_flex().child(field(&prev)));
                        }
                        fields = fields.child(field(f));
                    }
                }
            }
            if let Some(prev) = pending_short {
                fields = fields.child(h_flex().child(field(&prev)));
            }
            if !a.fields.is_empty() {
                card = card.child(fields.mt_1());
            }
            if !a.image_url.is_empty() {
                card = card.child(self.external_image(&a.image_url, 400., 240., &p));
            }
            if !a.footer.is_empty() {
                card = card.child(div().caption_size().text_color(p.muted()).child(a.footer.clone()));
            }
            let buttons: Vec<_> = a
                .actions
                .iter()
                .filter(|act| act.kind.is_empty() || act.kind == "button")
                .map(|act| {
                    let (entity, post_id, action_id) = (entity.clone(), post.id.clone(), act.id.clone());
                    let button = Button::new(SharedString::from(format!("{key}-a{i}-act-{}", act.id)))
                        .label(act.name.clone())
                        .small();
                    let button = match act.style.as_str() {
                        "primary" => button.primary(),
                        "danger" => button.danger(),
                        "success" | "good" => button.success(),
                        _ => button.outline(),
                    };
                    button.on_click(move |_, _, cx| {
                        entity.update(cx, |this, _| this.post_action(post_id.clone(), action_id.clone()));
                    })
                })
                .collect();
            if !buttons.is_empty() {
                card = card.child(h_flex().gap_2().mt_1().flex_wrap().children(buttons));
            }

            let mut block = v_flex().gap_1().mt_1();
            if !a.pretext.is_empty() {
                block = block.child(
                    div().body_size().child(
                        TextView::markdown(ElementId::Name(id("pretext")), markdown::prepare(&a.pretext))
                            .on_link_click(link_click()),
                    ),
                );
            }
            let thumb =
                (!a.thumb_url.is_empty()).then(|| div().p_2().child(self.external_image(&a.thumb_url, 64., 64., &p)));
            out.push(
                block
                    .child(
                        h_flex()
                            .max_w(px(680.))
                            .items_start()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(p.border())
                            .overflow_hidden()
                            .child(div().w(px(4.)).flex_none().self_stretch().bg(bar))
                            .child(card)
                            .children(thumb),
                    )
                    .into_any_element(),
            );
        }

        for (i, embed) in rich::embeds(post).into_iter().enumerate() {
            let id = SharedString::from(format!("{key}-e{i}"));
            let element = match embed {
                Embed::Link { url, site, title, description, image } => h_flex()
                    .id(id)
                    .mt_1()
                    .max_w(px(560.))
                    .gap_3()
                    .pl_3()
                    .pr_2()
                    .py_2()
                    .border_l_4()
                    .border_color(p.border())
                    .rounded_r(px(4.))
                    .bg(p.center_color.opacity(0.03))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover()))
                    .on_click(open(url))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .when(!site.is_empty(), |el| {
                                el.child(div().caption_size().text_color(p.muted()).child(site))
                            })
                            .when(!title.is_empty(), |el| {
                                el.child(div().font_semibold().text_color(p.link).child(title))
                            })
                            .when(!description.is_empty(), |el| {
                                el.child(div().secondary_size().text_color(p.muted()).line_clamp(3).child(description))
                            }),
                    )
                    .children(image.map(|u| self.external_image(&u, 80., 80., &p)))
                    .into_any_element(),
                Embed::Image { url, width, height } => {
                    let (w, h) = image_box(width, height);
                    div()
                        .id(id)
                        .mt_1()
                        .cursor_pointer()
                        .on_click(open(url.clone()))
                        .child(self.external_image(&url, w, h, &p))
                        .into_any_element()
                }
                Embed::Permalink { channel, message, user_id } => v_flex()
                    .mt_1()
                    .max_w(px(560.))
                    .px_3()
                    .py_2()
                    .gap_1()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(p.border())
                    .child(div().caption_size().text_color(p.muted()).child(t!(
                        "post.permalink_from",
                        author = self.user_name(&user_id),
                        channel = channel
                    )))
                    // The quoted message keeps its formatting; its height stays bounded.
                    .child(
                        div().secondary_size().max_h(px(90.)).overflow_hidden().child(
                            TextView::markdown(ElementId::Name(id), markdown::prepare(&message))
                                .on_link_click(link_click()),
                        ),
                    )
                    .into_any_element(),
            };
            out.push(element);
        }
        out
    }

    /// Pièces jointes d'un message : aperçus pour les images, cartes pour
    /// les autres fichiers.
    fn render_files(
        &self,
        entity: &Entity<Self>,
        files: &[FileInfo],
        key: &SharedString,
        p: &Palette,
    ) -> impl IntoElement {
        let p = *p;
        let mut images = h_flex().gap_2().flex_wrap();
        let mut others = v_flex().gap_1p5();
        // The viewer browses the pictures of the message.
        let gallery = self.gallery_of(files);
        for (ix, file) in files.iter().enumerate() {
            let id = SharedString::from(format!("{key}-{ix}"));
            if file.is_image() && !self.failed_previews.contains(&file.id) {
                let (w, h) = image_box(file.width, file.height);
                // An image with an id keeps its frame: animated GIFs play.
                let preview: AnyElement = match self.previews.get(&file.id) {
                    Some(image) => img(image.clone())
                        .id(SharedString::from(format!("preview-{}", file.id)))
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .into_any_element(),
                    None => div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .caption_size()
                        .text_color(p.muted())
                        .child(t!("files.loading_preview"))
                        .into_any_element(),
                };
                let (entity, file, gallery) = (entity.clone(), file.clone(), gallery.clone());
                let menu = image_menu(&entity, &file);
                images = images.child(
                    div()
                        .id(id)
                        .w(px(w))
                        .h(px(h))
                        .rounded(px(4.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(p.border())
                        .bg(p.center_color.opacity(0.04))
                        .cursor_pointer()
                        .child(preview)
                        .on_click(move |_, window, cx| {
                            let (file, gallery) = (file.clone(), gallery.clone());
                            entity.update(cx, |this, cx| this.open_gallery(file, gallery, window, cx));
                        })
                        .context_menu(menu),
                );
            } else {
                let (e1, e2) = (entity.clone(), entity.clone());
                let (f1, f2) = (file.clone(), file.clone());
                let kind = if file.extension.is_empty() {
                    t!("files.file").to_string()
                } else {
                    file.extension.to_uppercase()
                };
                others = others.child(
                    h_flex()
                        .id(id)
                        .w(px(360.))
                        .max_w_full()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(p.border())
                        .hover(|s| s.bg(p.hover()))
                        .child(div().text_size(px(26.)).child(file_icon(&file.extension)))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().secondary_size().font_semibold().child(file.name.clone()))
                                .child(
                                    div()
                                        .caption_size()
                                        .text_color(p.muted())
                                        .child(format!("{kind} · {}", file.human_size())),
                                ),
                        )
                        .child(
                            Button::new(SharedString::from(format!("{key}-{ix}-open")))
                                .icon(Icon::new(IconName::ExternalLink))
                                .small()
                                .ghost()
                                .accessibility_label(t!("common.open"))
                                .tooltip(t!("common.open"))
                                .on_click(move |_, window, cx| {
                                    let file = f1.clone();
                                    e1.update(cx, |this, cx| this.open_file(file, window, cx));
                                }),
                        )
                        .child(
                            Button::new(SharedString::from(format!("{key}-{ix}-dl")))
                                .icon(Icon::new(IconName::Download))
                                .small()
                                .ghost()
                                .accessibility_label(t!("common.download"))
                                .tooltip(t!("common.download"))
                                .on_click(move |_, _, cx| {
                                    let file = f2.clone();
                                    e2.update(cx, |this, cx| this.download(file, false, cx));
                                }),
                        ),
                );
            }
        }
        v_flex().gap_2().mt_1p5().child(images).child(others)
    }

    /// Fichiers en attente au-dessus de la zone de saisie.
    fn render_attachments(&self, pane: Pane, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let p = self.palette;
        let list: Vec<&super::Attachment> = self.attachments.iter().filter(|a| a.pane == pane).collect();
        if list.is_empty() {
            return None;
        }
        Some(h_flex().flex_wrap().gap_2().px_3().pt_2().children(list.into_iter().map(|a| {
            let local_id = a.local_id;
            let status = match (&a.file_id, &a.error) {
                (_, Some(err)) => div().text_color(p.error).child(t!("composer.upload_failed", error = err)),
                (Some(_), None) => div().text_color(p.muted()).child(human_size(a.size)),
                (None, None) if a.size > 0 && a.sent > 0 => {
                    let pct = (a.sent as f64 / a.size as f64 * 100.).min(99.) as u32;
                    div().text_color(p.muted()).child(t!("composer.uploading_pct", pct = pct))
                }
                (None, None) => div().text_color(p.muted()).child(t!("composer.uploading")),
            };
            let progress = (a.file_id.is_none() && a.error.is_none())
                .then(|| if a.size > 0 { (a.sent as f32 / a.size as f32).clamp(0.02, 1.) } else { 0.02 });
            let uploading = progress.is_some();
            h_flex()
                .relative()
                .overflow_hidden()
                .gap_2()
                .max_w(px(300.))
                .pl_2()
                .pr_1()
                .py_1()
                .rounded(px(4.))
                .border_1()
                .border_color(if a.error.is_some() { p.error } else { p.border() })
                .bg(p.center_color.opacity(0.04))
                .caption_size()
                .child(div().text_size(px(16.)).child(file_icon(a.name.rsplit_once('.').map(|(_, e)| e).unwrap_or(""))))
                .child(v_flex().min_w_0().child(div().truncate().font_semibold().child(a.name.clone())).child(status))
                .child(
                    Button::new(SharedString::from(format!("rm-att-{local_id}")))
                        .icon(Icon::new(IconName::X))
                        .xsmall()
                        .ghost()
                        .accessibility_label(if uploading {
                            t!("composer.cancel_upload")
                        } else {
                            t!("composer.remove_file")
                        })
                        .tooltip(if uploading { t!("composer.cancel_upload") } else { t!("composer.remove_file") })
                        .on_click(cx.listener(move |this, _, _, cx| this.remove_attachment(local_id, cx))),
                )
                // Barre de progression au bas de la puce.
                .children(
                    progress.map(|f| div().absolute().left_0().bottom_0().h(px(2.)).w(relative(f)).bg(p.button_bg)),
                )
        })))
    }

    /// Action clavier de la zone de saisie : prise par l'autocomplétion si
    /// des propositions sont affichées, sinon laissée à la zone de saisie.
    fn ac_action(&mut self, pane: Pane, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.autocomplete_key(pane, key, window, cx) || (key == "up" && self.edit_last_message(pane, window, cx)) {
            cx.stop_propagation();
        }
    }

    /// Propositions d'autocomplétion, au-dessus de la zone de saisie.
    fn render_autocomplete(&self, pane: Pane, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ac = self.autocomplete.as_ref().filter(|a| a.pane == pane && !a.items.is_empty())?;
        let p = self.palette;
        let title = match ac.kind {
            crate::backend::AcKind::User => t!("autocomplete.people"),
            crate::backend::AcKind::Channel => t!("sidebar.channels"),
            crate::backend::AcKind::Emoji => t!("autocomplete.emojis"),
            crate::backend::AcKind::Command => t!("autocomplete.commands"),
        };
        let rows = ac.items.iter().enumerate().map(|(i, item)| {
            let selected = i == ac.selected;
            let icon: AnyElement = match (&item.user_id, &item.glyph) {
                (Some(user_id), _) => self.avatar(user_id, 22., p.center_bg).into_any_element(),
                (_, Some(glyph)) => match self.custom_emojis.get(glyph) {
                    Some(image) => img(image.clone()).size(px(20.)).into_any_element(),
                    None => div().w(px(22.)).text_size(px(18.)).child(glyph.clone()).into_any_element(),
                },
                _ => div()
                    .w(px(22.))
                    .flex()
                    .justify_center()
                    .text_color(p.muted())
                    .child(
                        Icon::new(if item.label.starts_with('~') { IconName::Hash } else { IconName::SquareTerminal })
                            .size(px(15.)),
                    )
                    .into_any_element(),
            };
            h_flex()
                .id(SharedString::from(format!("ac-{pane:?}-{i}")))
                .gap_2()
                .px_3()
                .py_1()
                .cursor_pointer()
                .when(selected, |el| el.bg(p.button_bg.opacity(0.14)))
                .hover(|s| s.bg(p.button_bg.opacity(0.08)))
                .child(icon)
                .child(div().flex_none().font_semibold().child(item.label.clone()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .secondary_size()
                        .text_color(p.muted())
                        .child(item.detail.clone()),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.accept_suggestion(i, window, cx)))
        });
        Some(
            v_flex()
                .absolute()
                .left_5()
                .right_5()
                .bottom(relative(1.))
                .max_h(px(320.))
                .py_1()
                .rounded(px(6.))
                .border_1()
                .border_color(p.border())
                .bg(p.center_bg)
                .shadow_lg()
                .child(
                    h_flex()
                        .px_3()
                        .pb_1()
                        .caption_size()
                        .font_semibold()
                        .text_color(p.muted())
                        .child(div().flex_1().child(title)),
                )
                .children(rows)
                .into_any_element(),
        )
    }

    fn render_channel_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let state = self.channel_id.as_ref().and_then(|id| self.channels.get(id));
        let title = state.map(|c| self.channel_title(&c.channel)).unwrap_or_default();
        let partner = state.and_then(|c| c.channel.direct_partner(self.me_id()));
        // Description, puis en-tête (Markdown, liens cliquables) : les deux si la
        // place le permet, chacun tronqué sinon.
        let subtitle: Option<AnyElement> = match (&partner, state) {
            (Some(partner), _) => Some(self.status_label(partner).into_any_element()),
            (None, Some(c)) if !c.channel.purpose.is_empty() || !c.channel.header.is_empty() => {
                let (purpose, header) = (c.channel.purpose.clone(), c.channel.header.clone());
                Some(
                    h_flex()
                        .min_w_0()
                        .gap_2()
                        .when(!purpose.is_empty(), |el| {
                            el.child(div().flex_shrink(1.).min_w(px(60.)).truncate().child(purpose.clone()))
                        })
                        .when(!purpose.is_empty() && !header.is_empty(), |el| {
                            el.child(div().flex_none().w(px(1.)).h(px(11.)).bg(p.border()))
                        })
                        .when(!header.is_empty(), |el| {
                            el.child(
                                div().flex_1().min_w(px(60.)).max_h(px(18.)).overflow_hidden().child(
                                    TextView::markdown("channel-header-text", markdown::prepare(&header))
                                        .max_lines(1)
                                        .on_link_click(external_link_click(cx.entity())),
                                ),
                            )
                        })
                        .into_any_element(),
                )
            }
            _ => None,
        };
        let actions = self.channel_id.clone().zip(state).map(|(channel_id, state)| {
            let side = self.side.as_ref().map(|s| s.kind.clone());
            let icon_button = |id: &'static str, icon: IconName, on: bool, tip: SharedString| {
                Button::new(id)
                    .icon(Icon::new(icon))
                    .ghost()
                    .small()
                    .toggled(on)
                    .accessibility_label(tip.clone())
                    .tooltip(tip)
            };
            h_flex()
                .gap_1()
                .child(self.render_search_box(cx))
                .child(div().w(px(1.)).h(px(20.)).mx_1().bg(p.border()))
                .child(
                    icon_button(
                        "hdr-mentions",
                        IconName::AtSign,
                        side == Some(PanelKind::Mentions),
                        t!("header.mentions_tooltip").into(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.show_mentions(cx))),
                )
                .child(
                    icon_button(
                        "hdr-threads",
                        IconName::MessagesSquare,
                        side == Some(PanelKind::Threads),
                        t!("header.threads_tooltip").into(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.show_threads(cx))),
                )
                .child(
                    icon_button(
                        "hdr-files",
                        IconName::FolderOpen,
                        side == Some(PanelKind::Files),
                        t!("header.files_tooltip").into(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.show_files(cx))),
                )
                .when(!state.channel.is_direct(), |el| {
                    el.child(
                        icon_button(
                            "hdr-members",
                            IconName::Users,
                            self.settings.show_members,
                            if self.settings.show_members {
                                t!("header.hide_members")
                            } else {
                                t!("header.show_members")
                            }
                            .into(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_members(cx))),
                    )
                })
                .child(
                    Button::new("hdr-more")
                        .icon(Icon::new(IconName::Ellipsis))
                        .ghost()
                        .small()
                        .accessibility_label(t!("header.more_tooltip"))
                        .tooltip(t!("header.more_tooltip"))
                        .dropdown_menu_with_anchor(
                            Anchor::TopRight,
                            self.channel_menu(&channel_id, state.muted, true, cx),
                        ),
                )
        });
        // Favori et sourdine : signalés près du nom ; l'étoile reste cliquable.
        let flags = self.channel_id.clone().zip(state).map(|(channel_id, state)| {
            let favorite = self.is_favorite(&channel_id);
            h_flex()
                .gap_0p5()
                .flex_none()
                .child(
                    Button::new("hdr-favorite")
                        .icon(
                            Icon::new(if favorite { IconName::StarFill } else { IconName::Star })
                                .size(px(14.))
                                .text_color(if favorite { p.away } else { p.muted().opacity(0.6) }),
                        )
                        .ghost()
                        .xsmall()
                        .tooltip(if favorite { t!("channel_menu.unfavorite") } else { t!("channel_menu.favorite") })
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_favorite(channel_id.clone(), cx))),
                )
                .when(state.muted, |el| el.child(Icon::new(IconName::BellOff).size(px(14.)).text_color(p.muted())))
        });

        h_flex()
            .h(px(HEADER_HEIGHT))
            .flex_none()
            .items_end()
            .px(px(self.gutter(Pane::Channel)))
            .pb_4()
            .gap_3()
            .when(self.viewport_w < super::NARROW_SIDEBAR, |el| {
                el.child(
                    Button::new("hdr-channels")
                        .icon(Icon::new(IconName::Menu))
                        .ghost()
                        .small()
                        .accessibility_label(t!("sidebar.channels"))
                        .tooltip(t!("sidebar.channels"))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_drawer(super::Drawer::Channels, cx))),
                )
            })
            .when_some(partner.clone(), |el, partner| {
                el.child(div().pb_1().child(self.avatar(&partner, 36., p.center_bg)))
            })
            .child(
                v_flex()
                    .id("channel-title")
                    // Le nom garde sa largeur naturelle (au plus 60 % de l'en-tête,
                    // tronqué au-delà) ; la recherche rétrécit pour lui laisser la place.
                    .flex_none()
                    .max_w(relative(0.6))
                    .min_w(px(170.))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                        this.open_channel_card(ev.position(), window, cx)
                    }))
                    .when(self.side.as_ref().is_some_and(|s| s.kind == PanelKind::Channel), |el| {
                        el.text_color(p.button_bg)
                    })
                    .child(
                        h_flex()
                            .gap_1p5()
                            .min_w_0()
                            .display_size()
                            .font_bold()
                            .title_font()
                            .child(div().min_w_0().truncate().hover(|s| s.underline()).child(title))
                            .child(Icon::new(IconName::ChevronDown).size(px(18.)).text_color(p.muted()).flex_none())
                            .children(flags),
                    )
                    .when_some(subtitle, |el, sub| {
                        el.child(
                            div()
                                // Largeur nulle mais étirée : une longue description ne
                                // réclame pas de place, elle se tronque à celle du nom.
                                .w_0()
                                .min_w_full()
                                .mt_1()
                                .truncate()
                                .max_h(px(20.))
                                .overflow_hidden()
                                .secondary_size()
                                .text_color(p.muted())
                                .child(sub),
                        )
                    }),
            )
            .when(self.loading_older, |el| {
                el.child(div().caption_size().text_color(p.muted()).child(t!("messages.loading_history")))
            })
            .children(actions.map(|a| a.flex_grow(1.).flex_shrink(1.).min_w_0().overflow_hidden().justify_end()))
    }

    fn render_chat(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        // Revenu en bas : les messages arrivés entre-temps sont vus.
        if self.unseen_new > 0 && !self.scroller.read(cx).is_scrolled_up() {
            self.unseen_new = 0;
        }
        let entity = cx.entity();

        let error_banner = self.error.clone().map(|err| {
            h_flex()
                .px(px(self.gutter(Pane::Channel)))
                .py_2()
                .gap_2()
                .bg(p.error.opacity(0.12))
                .secondary_size()
                .text_color(p.error)
                .child(div().flex_1().child(err))
                .child(Button::new("dismiss-error").icon(Icon::new(IconName::X)).xsmall().ghost().on_click(
                    cx.listener(|this, _, _, cx| {
                        this.error = None;
                        cx.notify();
                    }),
                ))
        });

        let messages: AnyElement = if !self.loading_posts && self.posts.is_empty() && self.channel_id.is_some() {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_1()
                .child(div().title_size().font_semibold().title_font().child(t!("messages.empty_title")))
                .child(div().text_color(p.muted()).child(t!("messages.empty_hint")))
                .into_any_element()
        } else if self.loading_posts && self.posts.is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(p.muted())
                .child(t!("common.loading"))
                .into_any_element()
        } else {
            let entity = entity.clone();
            let toast = self.render_unread_toast(cx);
            div()
                .id("messages-region")
                .role(Role::Main)
                .aria_label(t!("a11y.messages"))
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    MessageScroller::new("messages", self.scroller.clone(), move |ix, _, cx| {
                        entity.read(cx).render_post(&entity, Pane::Channel, ix, cx)
                    })
                    .with_jump_button_label(t!("messages.jump_tooltip"))
                    .with_jump_button_renderer({
                        let (bg, fg) = (p.button_bg, p.button_color);
                        let label: SharedString = match self.unseen_new {
                            0 => t!("messages.jump_to_present").into(),
                            1 => t!("toast.new_below.one").into(),
                            n => t!("toast.new_below.other", count = n).into(),
                        };
                        move |b| b.label(label.clone()).bg(bg).text_color(fg).border_color(bg).shadow_md()
                    })
                    // Pas d'espace imposé entre les lignes : chaque message gère le sien.
                    .with_row_style(StyleRefinement::default().pb(px(0.)).px(px(0.))),
                )
                .child(swallow_wheel_at_tail(self.scroller.clone()))
                .children(toast)
                .into_any_element()
        };

        let info_banner = self.info.clone().map(|info| {
            h_flex()
                .px(px(self.gutter(Pane::Channel)))
                .py_2()
                .gap_2()
                .bg(p.button_bg.opacity(0.08))
                .secondary_size()
                .child(div().flex_1().child(info))
                .child(Button::new("dismiss-info").icon(Icon::new(IconName::X)).xsmall().ghost().on_click(cx.listener(
                    |this, _, _, cx| {
                        this.info = None;
                        cx.notify();
                    },
                )))
        });

        let main = v_flex()
            .id("center")
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(p.center_bg)
            .text_color(p.center_color)
            .relative()
            // Fichiers glissés depuis l'explorateur : joints au message.
            .on_drag_move::<ExternalPaths>(cx.listener(|this, ev: &DragMoveEvent<ExternalPaths>, _, cx| {
                this.on_file_drag(Pane::Channel, ev.bounds.contains(&ev.event.position), cx)
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.file_drag = None;
                this.add_files(Pane::Channel, paths.paths().to_vec(), cx);
            }))
            .children(self.channel_tint())
            .child(self.render_channel_header(cx))
            .children(self.render_bookmarks_bar(cx))
            .children(self.render_offline_banner())
            .children(self.render_update_banner(cx))
            .children(error_banner)
            .children(info_banner)
            .child(messages)
            .children(self.render_dm_warning())
            .child(if self.channel_id.as_deref().is_some_and(|id| self.is_archived(id)) {
                // Canal archivé : lecture seule.
                h_flex()
                    .flex_none()
                    .mx(px(self.gutter(Pane::Channel)))
                    .mb_4()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .rounded(px(8.))
                    .bg(p.center_color.opacity(0.06))
                    .secondary_size()
                    .text_color(p.muted())
                    .child(Icon::new(IconName::Archive).size(px(16.)))
                    .child(t!("browse.archived_banner"))
                    .into_any_element()
            } else {
                self.render_composer(Pane::Channel, cx).into_any_element()
            })
            .children(self.render_drop_zone(Pane::Channel));

        let thread_panel = self.thread.is_some().then(|| {
            let entity = entity.clone();
            let channel = self
                .channel_id
                .as_ref()
                .and_then(|id| self.channels.get(id))
                .map(|c| self.channel_title(&c.channel))
                .unwrap_or_default();
            v_flex()
                .id("thread-panel")
                .w(px(self.right_panel_width()))
                .h_full()
                .flex_none()
                .relative()
                .on_drag_move::<ExternalPaths>(cx.listener(|this, ev: &DragMoveEvent<ExternalPaths>, _, cx| {
                    this.on_file_drag(Pane::Thread, ev.bounds.contains(&ev.event.position), cx)
                }))
                .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                    this.file_drag = None;
                    this.add_files(Pane::Thread, paths.paths().to_vec(), cx);
                }))
                .bg(p.center_bg)
                .text_color(p.center_color)
                .border_l_1()
                .border_color(p.border())
                .child(
                    h_flex()
                        .h(px(62.))
                        .flex_none()
                        .px_5()
                        .gap_2()
                        .child(div().title_size().font_bold().title_font().child(t!("threads.thread")))
                        .child(div().flex_1().truncate().caption_size().text_color(p.muted()).child(channel))
                        .child(self.expand_button("expand-thread", cx))
                        .child(
                            Button::new("close-thread")
                                .icon(Icon::new(IconName::X))
                                .small()
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| this.close_thread(cx))),
                        ),
                )
                .child(
                    div().flex_1().min_h_0().child(
                        MessageScroller::new("thread", self.thread_scroller.clone(), move |ix, _, cx| {
                            entity.read(cx).render_post(&entity, Pane::Thread, ix, cx)
                        })
                        .jump_button(false)
                        .with_row_style(StyleRefinement::default().pb(px(0.)).px(px(0.))),
                    ),
                )
                .child(self.render_composer(Pane::Thread, cx))
                .children(self.render_drop_zone(Pane::Thread))
        });

        let side_panel = self.render_side_panel(cx);
        let thread_panel: Option<AnyElement> = thread_panel.map(IntoElement::into_any_element);
        let w = self.viewport_w;
        let narrow_sidebar = w < super::NARROW_SIDEBAR;
        let float_panels = w < super::NARROW_PANELS;
        // Les membres restent affichés, sauf quand un fil ou un panneau prend la place.
        let members_panel = if !float_panels && thread_panel.is_none() && side_panel.is_none() {
            self.render_members_panel(false, cx)
        } else {
            None
        };
        // Fenêtre étroite : fil ou panneau flottant à droite, au-dessus des messages.
        let (floating_panel, thread_panel, side_panel) =
            if float_panels { (thread_panel.or(side_panel), None, None) } else { (None, thread_panel, side_panel) };
        let drawer = self.drawer.filter(|d| match d {
            super::Drawer::Channels => narrow_sidebar,
            super::Drawer::Members => float_panels,
        });
        let drawer_el = drawer.map(|d| {
            let content: AnyElement = match d {
                super::Drawer::Channels => {
                    h_flex().h_full().child(self.render_team_bar(cx)).child(self.render_sidebar(cx)).into_any_element()
                }
                super::Drawer::Members => {
                    div().h_full().bg(p.center_bg).children(self.render_members_panel(true, cx)).into_any_element()
                }
            };
            let left = d == super::Drawer::Channels;
            div()
                .id("drawer-backdrop")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(black().opacity(0.3))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.drawer = None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("drawer")
                        .occlude()
                        .absolute()
                        .top_0()
                        .h_full()
                        .when(left, |el| el.left_0())
                        .when(!left, |el| el.right_0())
                        .shadow_xl()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(content),
                )
                .into_any_element()
        });
        let team_bar = TEAM_BAR_WIDTH;
        let layout = h_flex()
            .id("chat-root")
            .track_focus(&self.root_focus)
            .size_full()
            .bg(p.center_bg)
            .on_drag_move(cx.listener(move |this, ev: &DragMoveEvent<SidebarResize>, _, cx| {
                let x = (ev.event.position.x - ev.bounds.left()) / px(1.) - team_bar;
                this.resize_sidebar(x, cx);
            }))
            .on_drop(cx.listener(|this, _: &SidebarResize, _, _| this.end_resize()))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.end_resize()))
            .capture_any_mouse_up(cx.listener(|this, ev: &MouseUpEvent, window, cx| {
                if ev.button == MouseButton::Left {
                    this.selection_to_primary(window, cx);
                }
            }))
            // Mouse side buttons: channel history, like Alt+←/→.
            .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                if let MouseButton::Navigate(direction) = ev.button {
                    this.navigate_history(matches!(direction, NavigationDirection::Forward), window, cx);
                    cx.stop_propagation();
                }
            }))
            .when(!narrow_sidebar, |el| el.child(self.render_team_bar(cx)).child(self.render_sidebar(cx)))
            .child(main)
            .children(thread_panel)
            .children(side_panel)
            .children(members_panel)
            // Ctrl+K : aller à un canal.
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let k = &ev.keystroke;
                let (ctrl, shift, alt) = (k.modifiers.control, k.modifiers.shift, k.modifiers.alt);
                if (ctrl && !alt && (k.key == "/" || k.key == ":")) || k.key == "f1" {
                    this.open_shortcuts(cx);
                    cx.stop_propagation();
                    return;
                }
                // Historique : Alt+←/→, Cmd+[/] sur macOS (Alt+← y déplace d'un mot).
                let history = if cfg!(target_os = "macos") {
                    k.modifiers.platform && !shift && !alt && (k.key == "[" || k.key == "]")
                } else {
                    alt && !ctrl && !shift && (k.key == "left" || k.key == "right")
                };
                if history {
                    this.navigate_history(k.key == "right" || k.key == "]", window, cx);
                    cx.stop_propagation();
                    return;
                }
                if alt && ctrl && (k.key == "up" || k.key == "down") {
                    this.cycle_team(k.key == "down", cx);
                    cx.stop_propagation();
                    return;
                }
                // F6 : passe d'une zone de saisie à l'autre (messages, fil, recherche).
                if k.key == "f6" && !ctrl && !alt {
                    this.cycle_focus(shift, window, cx);
                    cx.stop_propagation();
                    return;
                }
                if ctrl && shift && !alt && k.key == "a" && this.dialog.is_none() {
                    this.open_settings(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if ctrl && shift && !alt && (k.key == "." || k.key == ">") {
                    this.toggle_panel_expanded(cx);
                    cx.stop_propagation();
                    return;
                }
                if ctrl && shift && !alt && k.key == "u" {
                    this.toggle_unread_filter(cx);
                    cx.stop_propagation();
                    return;
                }
                if ctrl && shift && !alt && k.key == "m" {
                    this.show_mentions(cx);
                    cx.stop_propagation();
                    return;
                }
                if ctrl && shift && !alt && k.key == "l" {
                    this.focus_composer(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if k.key == "escape" && shift && !ctrl && this.dialog.is_none() {
                    this.mark_team_read(cx);
                    cx.stop_propagation();
                    return;
                }
                if k.key == "up"
                    && shift
                    && !ctrl
                    && !alt
                    && this.composer.read(cx).focus_handle(cx).is_focused(window)
                    && this.reply_to_last(window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if k.key == "escape" && this.dialog.is_some() {
                    this.close_dialog(cx);
                    cx.stop_propagation();
                    return;
                }
                if k.modifiers.control && k.modifiers.shift && !k.modifiers.alt && k.key == "k" {
                    this.open_direct_dialog(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if k.key == "escape" && this.avatar_view.is_some() {
                    this.close_avatar(cx);
                    cx.stop_propagation();
                    return;
                }
                if k.key == "escape" && this.profile.is_some() {
                    this.close_profile(cx);
                    cx.stop_propagation();
                    return;
                }
                if k.key == "escape"
                    && (this.team_card.is_some() || this.add_members.is_some() || this.create.is_some())
                {
                    this.close_create(cx);
                    this.close_team_card(cx);
                    this.close_add_members(cx);
                    cx.stop_propagation();
                    return;
                }
                if k.modifiers.alt && !k.modifiers.control && (k.key == "up" || k.key == "down") {
                    this.cycle_channel(k.key == "down", k.modifiers.shift, window, cx);
                    cx.stop_propagation();
                    return;
                }
                if k.modifiers.control && !k.modifiers.shift && !k.modifiers.alt && k.key == "f" {
                    this.open_search(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if k.modifiers.control && !k.modifiers.shift && !k.modifiers.alt && k.key == "k" {
                    this.open_switcher(window, cx);
                    cx.stop_propagation();
                }
            }));

        div()
            .relative()
            .size_full()
            .child(layout)
            .children(
                floating_panel.map(|panel| {
                    div().absolute().top_0().right_0().h_full().shadow_xl().child(panel).into_any_element()
                }),
            )
            .children(drawer_el)
            .children(self.render_viewer(cx))
            .children(self.render_switcher(cx))
            .children(self.render_dialog(cx))
            .children(self.render_emoji_picker(cx))
            .children(self.render_profile_card(cx))
            .children(self.render_avatar_view(cx))
            .children(self.render_link_menu(cx))
            .children(self.render_context_popup())
            .children(self.render_team_card(cx))
            .children(self.render_add_members(cx))
            .children(self.render_create(cx))
    }

    /// Photo en médaillon, statut, poste, adresse, heure locale, bouton message.
    fn profile_body(&self, u: &User, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let uid = u.id.clone();
        let is_me = uid == self.me_id();
        // Déjà dans son message direct : pas de bouton « Envoyer un message ».
        let in_dm = self
            .channel_id
            .as_ref()
            .and_then(|id| self.channels.get(id))
            .and_then(|c| c.channel.direct_partner(self.me_id()))
            .is_some_and(|partner| partner == uid);
        let name = self.user_name(&uid);
        let mut photo = Avatar::new().name(name.clone()).size(px(96.));
        let has_photo = self.avatars.contains_key(&uid);
        if let Some(image) = self.avatars.get(&uid) {
            photo = photo.src(image.clone());
        }
        // A click on the picture shows it full size.
        let photo = div().id("profile-photo").rounded_full().child(photo).when(has_photo, |el| {
            let uid = uid.clone();
            el.cursor_pointer()
                .hover(|s| s.opacity(0.85))
                .tooltip(|window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(SharedString::from(t!("profile.enlarge_photo")))
                        .build(window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| this.open_avatar(uid.clone(), cx)))
        });
        let medallion =
            div().relative().flex_none().size(px(106.)).p(px(5.)).rounded_full().bg(p.center_bg).child(photo).child(
                div()
                    .absolute()
                    .right(px(6.))
                    .bottom(px(6.))
                    .size(px(24.))
                    .rounded_full()
                    .border_4()
                    .border_color(p.center_bg)
                    .bg(self.status_color(&uid)),
            );
        let line = |icon: IconName, text: String| {
            h_flex()
                .gap_2()
                .secondary_size()
                .child(div().flex_none().text_color(p.muted()).child(Icon::new(icon).size(px(15.))))
                .child(div().min_w_0().truncate().child(text))
        };
        let time = u.time_zone().and_then(|tz| local_time(&tz));
        let entity = cx.entity();
        v_flex()
            .child(div().h(px(PROFILE_BANNER)).bg(linear_gradient(
                120.,
                linear_color_stop(p.brand, 0.),
                linear_color_stop(p.button_bg, 1.),
            )))
            .child(
                v_flex()
                    .px_5()
                    .pb_5()
                    .gap_3()
                    .child(div().mt(-px(53.)).child(medallion))
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(div().title_size().font_bold().title_font().child(name))
                            .child(div().secondary_size().text_color(p.muted()).child(format!("@{}", u.username)))
                            .when(!u.position.is_empty(), |el| {
                                el.child(div().secondary_size().child(u.position.clone()))
                            }),
                    )
                    .children(self.status_line(&uid, 18.).map(|line| {
                        line.px_3().py_2().rounded(px(8.)).secondary_size().bg(p.center_color.opacity(0.06))
                    }))
                    .child(
                        v_flex()
                            .gap_2()
                            .pt_3()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .secondary_size()
                                    .child(div().mx(px(3.)).size(px(9.)).rounded_full().bg(self.status_color(&uid)))
                                    .child(self.status_label(&uid)),
                            )
                            .when(!u.email.is_empty(), |el| el.child(line(IconName::Mail, u.email.clone())))
                            .when_some(time, |el, (clock, gap)| {
                                el.child(
                                    h_flex()
                                        .gap_2()
                                        .items_start()
                                        .secondary_size()
                                        .child(
                                            div()
                                                .flex_none()
                                                .pt(px(2.))
                                                .text_color(p.muted())
                                                .child(Icon::new(IconName::Clock).size(px(15.))),
                                        )
                                        .child(
                                            v_flex().child(t!("profile.local_time", time = clock)).when(!is_me, |d| {
                                                d.child(div().caption_size().text_color(p.muted()).child(gap))
                                            }),
                                        ),
                                )
                            })
                            .when(u.is_system_admin(), |el| {
                                el.child(line(IconName::Shield, t!("profile.system_admin").to_string()))
                            }),
                    )
                    .when(!is_me && !in_dm, |el| {
                        el.child(
                            Button::new("profile-dm")
                                .primary()
                                .w_full()
                                .icon(Icon::new(IconName::SendHorizontal))
                                .label(t!("profile.send_message"))
                                .on_click(move |_, window, cx| {
                                    let uid = uid.clone();
                                    entity.update(cx, |this, cx| {
                                        this.profile = None;
                                        this.open_direct(uid, window, cx);
                                    });
                                }),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Mini-carte de profil : photo en médaillon, statut, adresse, heure locale.
    /// Fichiers glissés : la zone de dépôt suit le panneau survolé.
    fn on_file_drag(&mut self, pane: Pane, over: bool, cx: &mut Context<Self>) {
        let next = match (over, self.file_drag) {
            (true, _) => Some(pane),
            (false, Some(current)) if current == pane => None,
            (false, current) => current,
        };
        if next != self.file_drag {
            self.file_drag = next;
            cx.notify();
        }
    }

    /// Zone de dépôt par-dessus un panneau pendant qu'on y glisse des fichiers.
    fn render_drop_zone(&self, pane: Pane) -> Option<AnyElement> {
        if self.file_drag != Some(pane) || self.channel_id.is_none() {
            return None;
        }
        let p = self.palette;
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .p_3()
                .child(
                    v_flex()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .rounded(px(12.))
                        .border_2()
                        .border_dashed()
                        .border_color(p.button_bg)
                        .bg(p.center_bg.opacity(0.92))
                        .child(Icon::new(IconName::Paperclip).size(px(28.)).text_color(p.button_bg))
                        .child(div().title_size().font_semibold().child(t!("composer.drop_files")))
                        .child(div().secondary_size().text_color(p.muted()).child(t!(
                            "composer.drop_files_hint",
                            max = crate::api::human_size(self.max_file_size()),
                            count = super::MAX_FILES
                        ))),
                )
                .into_any_element(),
        )
    }

    /// Menu d'un lien (clic droit) : copier ou ouvrir l'adresse.
    /// The menu opened by a right click on a message, where the pointer was.
    fn render_context_popup(&self) -> Option<AnyElement> {
        let (menu, at) = self.context_popup.clone()?;
        Some(
            deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(div().occlude().child(menu)))
                .with_priority(1)
                .into_any_element(),
        )
    }

    fn render_link_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (url, at) = self.link_menu.clone()?;
        let p = self.palette;
        let row = |id: &'static str, icon: IconName, label: SharedString| {
            h_flex()
                .id(id)
                .gap_2()
                .px_3()
                .py_1p5()
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(p.hover()))
                .child(Icon::new(icon).size(px(15.)).text_color(p.muted()))
                .child(label)
        };
        let copy_url = url.clone();
        Some(
            div()
                .id("link-menu-backdrop")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_link_menu(cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| this.close_link_menu(cx)))
                .child(
                    v_flex()
                        .id("link-menu")
                        .occlude()
                        .absolute()
                        .left(at.x)
                        .top(at.y)
                        .w(px(super::LINK_MENU_WIDTH))
                        .p_1()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.border())
                        .bg(p.center_bg)
                        .text_color(p.center_color)
                        .secondary_size()
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .px_3()
                                .pt_1()
                                .pb_1p5()
                                .caption_size()
                                .text_color(p.muted())
                                .truncate()
                                .child(url.clone()),
                        )
                        .child(row("link-menu-copy", IconName::Copy, t!("link_menu.copy").into()).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.link_menu = None;
                                this.copy(copy_url.clone(), &t!("clipboard.link"), cx);
                            }),
                        ))
                        .child(row("link-menu-open", IconName::Link, t!("link_menu.open").into()).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.close_link_menu(cx);
                                open_link(&url, cx);
                            }),
                        )),
                )
                .into_any_element(),
        )
    }

    fn render_profile_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = self.profile.as_ref()?;
        let p = self.palette;
        let at = card.at;
        let body: AnyElement = match self.profile_user() {
            None => div()
                .p_5()
                .text_color(p.muted())
                .child(t!("profile.loading", username = card.username))
                .into_any_element(),
            Some(u) => self.profile_body(u, cx),
        };
        Some(
            div()
                .id("profile-backdrop")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_profile(cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| this.close_profile(cx)))
                .child(
                    div()
                        .id("profile-card")
                        .occlude()
                        .absolute()
                        .left(at.x)
                        .top(at.y)
                        .w(px(super::PROFILE_CARD_WIDTH))
                        .rounded(px(12.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(p.border())
                        .bg(p.center_bg)
                        .text_color(p.center_color)
                        .shadow_xl()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(body),
                )
                .into_any_element(),
        )
    }

    /// A profile picture full size, above the card it was opened from:
    /// a click outside it or Escape goes back to the card.
    fn render_avatar_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let uid = self.avatar_view.as_ref()?;
        let image = self.avatars.get(uid)?.clone();
        let light = white();
        let username = self.users.get(uid).map(|u| format!("@{}", u.username)).unwrap_or_default();
        let action = |id: &'static str, icon: IconName, tip: SharedString| {
            div()
                .id(id)
                .p_2()
                .rounded(px(6.))
                .cursor_pointer()
                .text_color(light.opacity(0.85))
                .hover(|s| s.bg(light.opacity(0.12)).text_color(light))
                .child(Icon::new(icon).size(px(20.)))
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
        };
        let bytes = image.bytes().to_vec();
        Some(
            div()
                .id("avatar-view")
                .occlude()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(self.palette.center_bg.blend(black().opacity(0.9)))
                .text_color(light)
                .on_click(cx.listener(|this, _, _, cx| this.close_avatar(cx)))
                .child(
                    v_flex()
                        .size_full()
                        .child(
                            h_flex()
                                .h(px(60.))
                                .flex_none()
                                .px_5()
                                .gap_2()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .child(div().truncate().font_semibold().child(self.user_name(uid)))
                                        .child(div().caption_size().text_color(light.opacity(0.6)).child(username)),
                                )
                                .child(action("avatar-copy", IconName::Copy, t!("image.copy").into()).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.image_to_clipboard(bytes.clone(), window, cx);
                                    }),
                                ))
                                .child(action("avatar-close", IconName::X, t!("viewer.close").into()).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.close_avatar(cx);
                                    }),
                                )),
                        )
                        .child(
                            div().flex_1().min_h_0().flex().items_center().justify_center().p_6().child(
                                // Mattermost keeps pictures at 128 px: shown larger
                                // than that, but not so much that it turns to mush.
                                img(image)
                                    .id("avatar-picture")
                                    .size(px(320.))
                                    .max_w_full()
                                    .max_h_full()
                                    .object_fit(ObjectFit::Contain)
                                    .rounded(px(16.))
                                    .on_click(|_, _, cx| cx.stop_propagation()),
                            ),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Panneau des messages épinglés, enregistrés ou des résultats de recherche.
    fn render_side_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let side = self.side.as_ref()?;
        let p = self.palette;
        let entity = cx.entity();
        let (title, subtitle) = match side.kind {
            PanelKind::Pinned => (t!("panels.pinned").to_string(), side.subject.clone()),
            PanelKind::Saved => (t!("panels.saved").to_string(), String::new()),
            PanelKind::Search => (t!("search.placeholder").to_string(), String::new()),
            PanelKind::Threads if self.threads_all => {
                (t!("threads.sidebar").to_string(), t!("threads.all_channels").to_string())
            }
            PanelKind::Threads => (
                t!("panels.threads").to_string(),
                self.channel_id
                    .as_ref()
                    .and_then(|id| self.channels.get(id))
                    .map(|c| self.channel_title(&c.channel))
                    .unwrap_or_default(),
            ),
            PanelKind::Mentions => (t!("panels.mentions").to_string(), t!("panels.all_teams").to_string()),
            PanelKind::Channel => (t!("panels.about").to_string(), String::new()),
            PanelKind::Files => (
                t!("panels.files").to_string(),
                self.channel_id
                    .as_ref()
                    .and_then(|id| self.channels.get(id))
                    .map(|c| self.channel_title(&c.channel))
                    .unwrap_or_default(),
            ),
        };
        let searching = side.kind == PanelKind::Search;
        let body: AnyElement = if side.kind == PanelKind::Threads {
            self.render_threads_list(cx)
        } else if side.kind == PanelKind::Files {
            self.render_files_panel(cx)
        } else if side.kind == PanelKind::Channel {
            self.render_channel_info(cx).unwrap_or_else(|| div().into_any_element())
        } else {
            match &side.posts {
                None => div().p_5().text_color(p.muted()).child(t!("common.loading")).into_any_element(),
                Some(posts) if posts.is_empty() && searching && side.subject.is_empty() => {
                    div().p_5().text_color(p.muted()).child(t!("search.empty_hint")).into_any_element()
                }
                Some(posts) if posts.is_empty() => div()
                    .p_5()
                    .text_color(p.muted())
                    .child(match side.kind {
                        PanelKind::Pinned => t!("panels.pinned_empty"),
                        PanelKind::Saved => t!("panels.saved_empty"),
                        PanelKind::Search => t!("search.no_results"),
                        PanelKind::Threads => "".into(),
                        PanelKind::Mentions => t!("panels.mentions_empty"),
                        PanelKind::Files | PanelKind::Channel => "".into(),
                    })
                    .into_any_element(),
                Some(posts) => v_flex()
                    .id("side-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(posts.iter().map(|post| {
                        let channel = match self.channels.get(&post.channel_id) {
                            Some(c) => self.channel_title(&c.channel),
                            None => self
                                .channel_teams
                                .get(&post.channel_id)
                                .and_then(|t| self.teams.iter().find(|team| &team.id == t))
                                .map(|team| t!("search.other_team", team = team.display_name).to_string())
                                .unwrap_or_default(),
                        };
                        let (entity, jump) = (entity.clone(), post.clone());
                        let custom: Vec<String> = post.metadata.emojis.iter().map(|e| e.name.clone()).collect();
                        v_flex()
                            .id(SharedString::from(format!("side-{}", post.id)))
                            .px_5()
                            .py_3()
                            .gap_1()
                            .cursor_pointer()
                            .hover(|s| s.bg(p.hover()))
                            .child(
                                h_flex()
                                    .gap_1()
                                    .caption_size()
                                    .text_color(p.muted())
                                    .child(self.channel_badge_by_id(&post.channel_id, 16.))
                                    .child(channel),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(self.post_avatar(post, 24., p.center_bg))
                                    .child(div().font_semibold().child(self.user_name(&post.user_id)))
                                    .child(div().caption_size().text_color(p.muted()).child(format!(
                                        "{}, {}",
                                        day_label(post.create_at),
                                        format_hour(post.create_at)
                                    ))),
                            )
                            .child(
                                div().body_size().line_clamp(6).child(
                                    TextView::markdown(
                                        SharedString::from(format!("side-text-{}", post.id)),
                                        markdown::prepare_for(&post.message, &custom, Some(&post.channel_id)),
                                    )
                                    // No pictures in this short extract.
                                    .image_source(image_resolver(self.custom_emojis.clone(), Arc::default())),
                                ),
                            )
                            .on_click(move |_, window, cx| {
                                let post = jump.clone();
                                entity.update(cx, |this, cx| this.jump_to_post(post, window, cx));
                            })
                    }))
                    .into_any_element(),
            }
        };
        Some(
            v_flex()
                .w(px(self.right_panel_width()))
                .h_full()
                .flex_none()
                .bg(p.center_bg)
                .text_color(p.center_color)
                .border_l_1()
                .border_color(p.border())
                .child(
                    h_flex()
                        .h(px(62.))
                        .flex_none()
                        .px_5()
                        .gap_2()
                        .child(div().title_size().font_bold().title_font().child(title))
                        .child(div().flex_1().truncate().caption_size().text_color(p.muted()).child(subtitle))
                        .child(self.expand_button("expand-side", cx))
                        .child(
                            Button::new("close-side")
                                .icon(Icon::new(IconName::X))
                                .small()
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| this.close_side(cx))),
                        ),
                )
                .when(searching && !side.subject.is_empty(), |el| {
                    // Recherche en cours, en jetons : un clic sur × retire le filtre.
                    el.child(
                        h_flex().flex_wrap().gap_1p5().px_4().py_2p5().border_b_1().border_color(p.border()).children(
                            search_tokens(&side.subject).into_iter().enumerate().map(|(i, token)| {
                                let filter = token.contains(':') || token.starts_with('#') || token.starts_with('-');
                                h_flex()
                                    .id(SharedString::from(format!("tok-{i}")))
                                    .gap_1()
                                    .pl_2()
                                    .pr_1()
                                    .py_0p5()
                                    .rounded(px(6.))
                                    .caption_size()
                                    .bg(if filter { p.link.opacity(0.12) } else { p.center_color.opacity(0.08) })
                                    .text_color(if filter { p.link } else { p.center_color })
                                    .child(token)
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("tok-x-{i}")))
                                            .rounded(px(4.))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(p.center_color.opacity(0.12)))
                                            .child(Icon::new(IconName::X).size(px(12.)))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.remove_search_token(i, window, cx)
                                            })),
                                    )
                            }),
                        ),
                    )
                })
                .child(body)
                .into_any_element(),
        )
    }

    /// Liste des fils suivis : message d'origine, participants, réponses non lues.
    fn render_threads_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let Some(all) = &self.threads else {
            return div().p_5().text_color(p.muted()).child(t!("common.loading")).into_any_element();
        };
        let current = self.channel_id.clone().unwrap_or_default();
        let threads: Vec<_> = all
            .iter()
            .filter(|t| {
                if self.threads_all {
                    !self.threads_unread || t.unread_replies > 0
                } else {
                    t.post.channel_id == current
                }
            })
            .collect();
        let toolbar = self.threads_all.then(|| self.render_threads_toolbar(cx));
        if threads.is_empty() {
            let empty = if self.threads_all && self.threads_unread {
                t!("threads.no_unread")
            } else if self.threads_all {
                t!("threads.empty_all")
            } else {
                t!("threads.empty")
            };
            return v_flex().children(toolbar).child(div().p_5().text_color(p.muted()).child(empty)).into_any_element();
        }
        let entity = cx.entity();
        let list =
            v_flex().id("threads-list").flex_1().min_h_0().overflow_y_scroll().children(threads.into_iter().map(|t| {
                let channel =
                    self.channels.get(&t.post.channel_id).map(|c| self.channel_title(&c.channel)).unwrap_or_default();
                let unread = t.unread_replies > 0;
                let (entity, jump) = (entity.clone(), t.post.clone());
                let replies = if t.reply_count == 1 {
                    t!("threads.replies.one")
                } else {
                    t!("threads.replies.other", count = t.reply_count)
                };
                v_flex()
                    .id(SharedString::from(format!("thr-{}", t.id)))
                    .px_5()
                    .py_3()
                    .gap_1()
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover()))
                    .child(
                        h_flex()
                            .gap_1()
                            .caption_size()
                            .text_color(p.muted())
                            .child(self.channel_badge_by_id(&t.post.channel_id, 16.))
                            .child(div().flex_1().child(channel))
                            .when(unread, |el| {
                                el.child(
                                    div()
                                        .px_1p5()
                                        .rounded_full()
                                        .font_bold()
                                        .bg(if t.unread_mentions > 0 { p.mention_bg } else { p.button_bg })
                                        .text_color(if t.unread_mentions > 0 {
                                            p.mention_color
                                        } else {
                                            p.button_color
                                        })
                                        .child(if t.unread_replies == 1 {
                                            t!("threads.new_replies.one")
                                        } else {
                                            t!("threads.new_replies.other", count = t.unread_replies)
                                        }),
                                )
                            }),
                    )
                    .child(
                        h_flex().gap_2().child(self.post_avatar(&t.post, 22., p.center_bg)).child(
                            div()
                                .when(unread, |el| el.font_bold())
                                .when(!unread, |el| el.font_semibold())
                                .child(self.user_name(&t.post.user_id)),
                        ),
                    )
                    .child(div().secondary_size().line_clamp(2).child(markdown::plain_text(&t.post.message)))
                    .child(
                        h_flex()
                            .gap_2()
                            .mt_0p5()
                            .caption_size()
                            .text_color(p.muted())
                            .child(h_flex().pl(px(6.)).children(t.participants.iter().take(5).map(|u| {
                                // Avatars empilés, légèrement décalés, cerclés du fond.
                                let mut avatar = Avatar::new().name(self.user_name(&u.id)).size(px(20.));
                                if let Some(image) = self.avatars.get(&u.id) {
                                    avatar = avatar.src(image.clone());
                                }
                                let (entity, uid) = (entity.clone(), u.id.clone());
                                div()
                                    .id(SharedString::from(format!("thr-{}-{}", t.id, u.id)))
                                    .ml(-px(6.))
                                    .p(px(2.))
                                    .rounded_full()
                                    .bg(p.center_bg)
                                    .child(avatar)
                                    .on_click(move |ev, window, cx| {
                                        cx.stop_propagation();
                                        let (uid, at) = (uid.clone(), ev.position());
                                        entity.update(cx, |this, cx| this.open_profile(uid, at, window, cx));
                                    })
                            })))
                            .when(t.participants.len() > 5, |el| el.child(format!("+{}", t.participants.len() - 5)))
                            .child(div().text_color(p.link).font_semibold().child(replies))
                            .child(t!("threads.last_reply", day = day_label_inline(t.last_reply_at))),
                    )
                    .on_click(move |_, window, cx| {
                        let post = jump.clone();
                        entity.update(cx, |this, cx| this.jump_to_post(post, window, cx));
                    })
            }));
        v_flex().flex_1().min_h_0().children(toolbar).child(list).into_any_element()
    }

    /// Liste permanente des membres du canal, par statut (comme Discord).
    /// The channel on screen is a conversation with one person.
    fn in_direct_message(&self) -> bool {
        self.channel_id.as_ref().and_then(|id| self.channels.get(id)).is_some_and(|c| c.channel.is_direct())
    }

    fn render_members_panel(&self, in_drawer: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.settings.show_members && !in_drawer {
            return None;
        }
        let channel_id = self.channel_id.as_ref()?;
        let p = self.palette;
        // A direct message has no list of members: the profile of the other
        // person opens from their name in the header.
        if self.in_direct_message() {
            return None;
        }
        let (ids, total) = match self.members.get(channel_id) {
            Some((ids, total)) => (ids.clone(), *total),
            None => (Vec::new(), 0),
        };
        let channel_admins = self.channel_admins.get(channel_id);
        let is_admin = |id: &String| {
            channel_admins.is_some_and(|a| a.contains(id)) || self.users.get(id).is_some_and(|u| u.is_system_admin())
        };
        let status = |id: &String| {
            self.statuses
                .get(id)
                .map(String::as_str)
                .filter(|s| matches!(*s, "online" | "away" | "dnd"))
                .unwrap_or("offline")
        };
        // Groupes désignés par un identifiant stable ; le titre affiché est traduit.
        let groups: [(&str, MemberFilter<'_>); 5] = [
            ("admins", Box::new(|id| is_admin(id))),
            ("online", Box::new(|id| !is_admin(id) && status(id) == "online")),
            ("away", Box::new(|id| !is_admin(id) && status(id) == "away")),
            ("dnd", Box::new(|id| !is_admin(id) && status(id) == "dnd")),
            ("offline", Box::new(|id| !is_admin(id) && status(id) == "offline")),
        ];
        let mut list = v_flex().id("members-list").flex_1().min_h_0().overflow_y_scroll().pb_3();
        for (title, keep) in groups {
            let mut people: Vec<&String> = ids.iter().filter(|id| keep(id)).collect();
            if people.is_empty() {
                continue;
            }
            // Administrateurs : ceux en ligne d'abord.
            people.sort_by_key(|id| (status(id) == "offline", crate::fuzzy::fold(&self.user_name(id))));
            let collapsed = self.collapsed_member_groups.contains(title);
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("mgrp-{title}")))
                    .flex_none()
                    .h(px(28.))
                    .mt_3()
                    .mx_2()
                    .px_2()
                    .gap_1p5()
                    .rounded(px(6.))
                    .secondary_size()
                    .font_bold()
                    .title_font()
                    .text_color(p.center_color.opacity(0.85))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover()))
                    .child(div().flex_none().w(px(14.)).text_color(p.muted()).child(
                        Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(13.)),
                    ))
                    .child(div().flex_none().child(member_group_title(title)))
                    .child(
                        div()
                            .flex_none()
                            .caption_size()
                            .font_semibold()
                            .text_color(p.muted())
                            .child(people.len().to_string()),
                    )
                    .child(div().flex_1())
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_member_group(title, cx))),
            );
            if collapsed {
                continue;
            }
            let manage = self.can_manage_members(channel_id);
            for id in people {
                let user_id = id.clone();
                let offline = status(id) == "offline";
                let menu = (manage && id != self.me_id()).then(|| self.member_menu(channel_id, id, cx));
                let role = (title == "admins").then(|| -> SharedString {
                    if self.users.get(id).is_some_and(|u| u.is_system_admin()) {
                        t!("members.system_admin").into()
                    } else {
                        t!("members.channel_admin").into()
                    }
                });
                let row = h_flex()
                    .id(SharedString::from(format!("mbr-{id}")))
                    .flex_none()
                    .gap_2()
                    .mx_2()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .when(offline, |el| el.opacity(0.55))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover()))
                    .child(self.avatar(id, 28., p.center_bg))
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .gap_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .body_size()
                                            .font_semibold()
                                            .when(role.is_some(), |d| d.text_color(group_color("admins", &p)))
                                            .child(self.user_name(id)),
                                    )
                                    .children(self.status_emoji(id, 14., cx)),
                            )
                            .when_some(self.users.get(id).map(|u| u.username.clone()), |el, name| {
                                el.child(
                                    div().truncate().caption_size().text_color(p.muted()).child(format!("@{name}")),
                                )
                            }),
                    )
                    .when_some(role, |el, role| {
                        el.child(div().flex_1()).child(
                            div()
                                .flex_none()
                                .text_color(p.muted())
                                .child(Icon::new(IconName::Shield).size(px(14.)))
                                .id(SharedString::from(format!("mbr-role-{id}")))
                                .tooltip(move |window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(role.clone()).build(window, cx)
                                }),
                        )
                    })
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        this.open_profile(user_id.clone(), ev.position(), window, cx)
                    }));
                list = list.child(match menu {
                    Some(menu) => row.context_menu(menu).into_any_element(),
                    None => row.into_any_element(),
                });
            }
        }
        let hidden = total - ids.len() as i64;
        if hidden > 0 {
            list = list.child(
                div()
                    .px_4()
                    .pt_3()
                    .caption_size()
                    .text_color(p.muted())
                    .child(t!("members.hidden_count", count = hidden)),
            );
        }
        Some(
            v_flex()
                .w(px(240.))
                .h_full()
                .flex_none()
                .bg(p.center_color.opacity(0.02))
                .text_color(p.center_color)
                .border_l_1()
                .border_color(p.border())
                .child(
                    h_flex()
                        .h(px(62.))
                        .flex_none()
                        .px_4()
                        .gap_2()
                        .child(div().title_size().font_bold().title_font().child(t!("members.title")))
                        .when(total > 0, |el| {
                            el.child(div().secondary_size().text_color(p.muted()).child(total.to_string()))
                        })
                        .child(div().flex_1())
                        // Adding someone: the same window as "Add members" in
                        // the menu of the channel. Not in a group message,
                        // whose members cannot change.
                        .when(self.channels.get(channel_id).is_some_and(|c| !c.channel.is_group()), |el| {
                            let id = channel_id.clone();
                            el.child(
                                plus_button("members-add", p.center_color, 32.)
                                    .accessibility_label(t!("channel_menu.add_members"))
                                    .tooltip(t!("channel_menu.add_members"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_add_members(id.clone(), window, cx)
                                    })),
                            )
                        }),
                )
                .when(ids.is_empty(), |el| el.child(div().p_4().text_color(p.muted()).child(t!("common.loading"))))
                .child(list)
                .into_any_element(),
        )
    }

    /// Bandeau d'orthographe au-dessus de la saisie : premier mot inconnu,
    /// propositions cliquables, « Ajouter au dictionnaire ».
    /// Bulle d'un mot souligné (curseur posé dessus) : propositions et
    /// « Ajouter au dictionnaire », au-dessus de la zone de saisie.
    fn render_spelling(&self, pane: Pane, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (popup_pane, word) = self.spell_popup.as_ref()?;
        if *popup_pane != pane {
            return None;
        }
        let found = self.misspellings.get(&pane)?.iter().find(|m| &m.word == word)?;
        let p = self.palette;
        let word = word.clone();
        let learn = word.clone();
        Some(
            h_flex()
                .id(SharedString::from(format!("spell-popup-{pane:?}")))
                .occlude()
                .absolute()
                .bottom_full()
                .left(px(56.))
                .mb_0p5()
                .p_1()
                .gap_1()
                .rounded(px(8.))
                .border_1()
                .border_color(p.border())
                .bg(p.center_bg)
                .shadow_md()
                .secondary_size()
                .children(found.suggestions.iter().enumerate().map(|(i, s)| {
                    let (w, s2) = (word.clone(), s.clone());
                    div()
                        .id(SharedString::from(format!("sp-{pane:?}-{i}")))
                        .px_2()
                        .py_0p5()
                        .rounded(px(6.))
                        .font_semibold()
                        .cursor_pointer()
                        .hover(|st| st.bg(p.hover()))
                        .child(s.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.correct_spelling(pane, w.clone(), s2.clone(), window, cx)
                        }))
                }))
                .when(found.suggestions.is_empty(), |el| {
                    el.child(div().px_2().text_color(p.muted()).child(t!("spelling.no_suggestions")))
                })
                .child(div().w(px(1.)).h(px(16.)).mx_0p5().bg(p.border()))
                .child(
                    h_flex()
                        .id(SharedString::from(format!("sp-learn-{pane:?}")))
                        .gap_1()
                        .px_2()
                        .py_0p5()
                        .rounded(px(6.))
                        .text_color(p.muted())
                        .cursor_pointer()
                        .hover(|st| st.bg(p.hover()).text_color(p.center_color))
                        .child(Icon::new(IconName::Plus).size(px(14.)))
                        .child(t!("spelling.add_to_dictionary"))
                        .on_click(cx.listener(move |this, _, _, cx| this.learn_word(pane, learn.clone(), cx))),
                )
                .into_any_element(),
        )
    }

    /// "Click to open threads" (Display settings of the web client): on
    /// unless the user turned it off.
    fn click_opens_thread(&self) -> bool {
        let pref = self.raw_prefs.iter().find(|p| p.category == "display_settings" && p.name == "click_to_reply");
        pref.is_none_or(|p| p.value != "false")
    }

    /// Pastilles des @mentions et #étiquettes dans le texte des messages.
    fn tag_plugin(&self, entity: &Entity<Self>) -> TagPlugin {
        TagPlugin {
            me: self.me.as_ref().map(|u| u.username.clone()).unwrap_or_default(),
            keywords: markdown::keywords(),
            palette: self.palette,
            app: entity.downgrade(),
        }
    }

    /// Colours for `diff` code blocks.
    fn diff_plugin(&self) -> DiffPlugin {
        DiffPlugin { dark: self.palette.is_dark() }
    }

    /// Champ de recherche permanent de l'en-tête, avec ses propositions.
    fn render_search_box(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        // Panneau ou fil ouvert, ou colonne trop étroite pour un champ lisible
        // à côté du nom du canal : une loupe ; le champ apparaît dans les propositions.
        let compact = self.side.is_some() || self.thread.is_some() || self.column_width(Pane::Channel) < 680.;
        if compact {
            return div()
                .id("search-box")
                .relative()
                .flex_none()
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" && this.search_open {
                        this.search_open = false;
                        window.blur(cx);
                        cx.notify();
                    }
                }))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    if this.search_open {
                        this.search_open = false;
                        cx.notify();
                    }
                }))
                .child(
                    Button::new("hdr-search")
                        .icon(Icon::new(IconName::Search))
                        .ghost()
                        .small()
                        .toggled(self.search_open)
                        .accessibility_label(t!("search.tooltip"))
                        .tooltip(t!("search.tooltip"))
                        .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx))),
                )
                .when(self.search_open, |el| el.child(deferred(self.render_search_dropdown(cx)).with_priority(2)))
                .into_any_element();
        }
        div()
            .id("search-box")
            .relative()
            .w(px(250.))
            .min_w(px(120.))
            .flex_shrink(1.)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" && this.search_open {
                    this.search_open = false;
                    window.blur(cx);
                    cx.notify();
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.search_open {
                    this.search_open = false;
                    cx.notify();
                }
            }))
            .child({
                let open = self.search_open;
                let empty = self.search_input.read(cx).value().is_empty();
                h_flex()
                    .id("search-field")
                    .h(px(32.))
                    .pl_3()
                    .pr_1p5()
                    .gap_2()
                    .rounded_full()
                    .border_1()
                    .cursor_text()
                    .map(|el| {
                        if open {
                            el.bg(p.center_bg).border_color(p.button_bg.opacity(0.7)).shadow_sm()
                        } else {
                            el.bg(p.center_color.opacity(0.06))
                                .border_color(transparent_black())
                                .hover(|s| s.bg(p.center_color.opacity(0.09)))
                        }
                    })
                    .child(Icon::new(IconName::Search).size(px(15.)).text_color(if open {
                        p.button_bg
                    } else {
                        p.muted()
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            // Linux: a middle click pastes the primary selection.
                            .on_mouse_down(
                                MouseButton::Middle,
                                cx.listener(|this, _, window, cx| {
                                    if let Some(text) = primary_text(cx) {
                                        this.search_input.update(cx, |state, cx| {
                                            state.focus(window, cx);
                                            state.insert(text, window, cx);
                                        });
                                        cx.stop_propagation();
                                    }
                                }),
                            )
                            .child(Input::new(&self.search_input).appearance(false).small()),
                    )
                    .when(!open && empty, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .px_1p5()
                                .rounded(px(5.))
                                .border_1()
                                .border_color(p.center_color.opacity(0.14))
                                .caption_size()
                                .text_color(p.muted())
                                .child("Ctrl F"),
                        )
                    })
                    .when(!empty, |el| {
                        el.child(
                            div()
                                .id("search-clear")
                                .flex_none()
                                .p_1()
                                .rounded_full()
                                .cursor_pointer()
                                .text_color(p.muted())
                                .hover(|s| s.bg(p.center_color.opacity(0.1)))
                                .child(Icon::new(IconName::X).size(px(13.)))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.search_input.update(cx, |s, cx| s.set_value("", window, cx));
                                    cx.notify();
                                })),
                        )
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx)))
            })
            .when(self.search_open, |el| el.child(deferred(self.render_search_dropdown(cx)).with_priority(2)))
            .into_any_element()
    }

    /// Propositions : filtres, suggestions pour ce canal, étiquettes, recherches récentes.
    fn render_search_dropdown(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let value = self.search_input.read(cx).value().to_string();
        let word = value.rsplit(' ').next().unwrap_or("").to_string();
        let section = |title: SharedString| {
            div().px_2().pt_2().pb_1().caption_size().font_semibold().text_color(p.muted()).child(title)
        };
        // Une ligne cliquable qui insère un filtre (ou lance une recherche).
        let row =
            |id: String, icon: AnyElement, label: String, hint: String, action: SearchPick, cx: &mut Context<Self>| {
                h_flex()
                    .id(SharedString::from(id))
                    .gap_2()
                    .px_2()
                    .py_1p5()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover()))
                    .child(div().flex_none().w(px(22.)).flex().justify_center().text_color(p.muted()).child(icon))
                    .child(div().flex_1().min_w_0().truncate().secondary_size().child(label))
                    .child(div().flex_none().caption_size().text_color(p.muted()).child(hint))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            match &action {
                                SearchPick::Insert(t) => this.insert_search_token(t.clone(), window, cx),
                                SearchPick::Run(t) => {
                                    this.search_for(t.clone(), window, cx);
                                    window.blur(cx);
                                }
                            }
                        }),
                    )
            };
        let icon = |name: IconName| Icon::new(name).size(px(15.)).into_any_element();
        let mut list = v_flex().p_1();
        let lower = crate::fuzzy::fold(&word);

        if let Some(prefix) = word.strip_prefix("from:").or_else(|| word.strip_prefix('@')) {
            // People already known, found by any of their names: username,
            // first and last name, nickname. The best matches come first.
            let mut people: Vec<(u8, &User)> =
                self.users.values().filter_map(|u| super::person_rank(u, prefix).map(|rank| (rank, u))).collect();
            people.sort_by_cached_key(|(rank, u)| (*rank, crate::fuzzy::fold(&u.username)));
            list = list.child(section(t!("search.from_section").into()));
            for (_, u) in people.into_iter().take(7) {
                let avatar = self.avatar(&u.id, 20., p.center_bg).into_any_element();
                let name = u.real_name();
                list = list.child(row(
                    format!("sg-u-{}", u.id),
                    avatar,
                    if name.is_empty() { self.user_name(&u.id) } else { name },
                    format!("@{}", u.username),
                    SearchPick::Insert(format!("from:{}", u.username)),
                    cx,
                ));
            }
        } else if let Some(prefix) = word.strip_prefix("in:").or_else(|| word.strip_prefix('~')) {
            let prefix = crate::fuzzy::fold(prefix);
            let mut channels: Vec<_> = self
                .channels
                .values()
                .filter(|c| !c.channel.is_direct() && !c.channel.is_group())
                .filter(|c| {
                    crate::fuzzy::fold(&c.channel.name).starts_with(&prefix)
                        || crate::fuzzy::fold(&c.channel.display_name).contains(&prefix)
                })
                .collect();
            channels.sort_by_key(|c| std::cmp::Reverse(c.channel.recency()));
            list = list.child(section(t!("search.in_section").into()));
            for c in channels.into_iter().take(7) {
                let lock = if c.channel.kind == "P" { IconName::Lock } else { IconName::Hash };
                list = list.child(row(
                    format!("sg-c-{}", c.channel.id),
                    icon(lock),
                    self.channel_title(&c.channel),
                    format!("~{}", c.channel.name),
                    SearchPick::Insert(format!("in:{}", c.channel.name)),
                    cx,
                ));
            }
        } else if word.starts_with('#') && word.len() > 1 {
            list = list.child(section(t!("search.hashtags").into()));
            for tag in
                self.recent_hashtags().into_iter().filter(|t| crate::fuzzy::fold(t).starts_with(&lower[1..])).take(7)
            {
                list = list.child(row(
                    format!("sg-h-{tag}"),
                    icon(IconName::Hash),
                    tag.clone(),
                    String::new(),
                    SearchPick::Insert(format!("#{tag}")),
                    cx,
                ));
            }
        } else {
            // Filtres de la syntaxe Mattermost, en pastilles.
            let filters: [(&str, SharedString, &str); 6] = [
                ("from:", t!("search.filter_from").into(), "sg-f-from"),
                ("in:", t!("search.filter_in").into(), "sg-f-in"),
                ("on:", t!("search.filter_on").into(), "sg-f-on"),
                ("after:", t!("search.filter_after").into(), "sg-f-after"),
                ("before:", t!("search.filter_before").into(), "sg-f-before"),
                ("-", t!("search.filter_exclude").into(), "sg-f-not"),
            ];
            list = list.child(section(t!("search.filters").into())).child(
                h_flex().flex_wrap().gap_1p5().px_2().pb_1().children(filters.into_iter().map(|(token, label, id)| {
                    let token = token.to_string();
                    h_flex()
                        .id(id)
                        .gap_1()
                        .px_2()
                        .py_0p5()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(p.border())
                        .cursor_pointer()
                        .caption_size()
                        .hover(|s| s.bg(p.hover()))
                        .child(div().font_semibold().text_color(p.link).child(token.clone()))
                        .child(div().text_color(p.muted()).child(label))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.insert_search_token(token.clone(), window, cx);
                            }),
                        )
                })),
            );

            // Suggestions toutes prêtes pour ce canal et cette personne.
            list = list.child(section(t!("search.suggestions").into()));
            let current = self.channel_id.as_ref().and_then(|id| self.channels.get(id));
            if let Some(c) = current {
                match c.channel.direct_partner(self.me_id()).and_then(|id| self.users.get(&id)) {
                    Some(partner) => {
                        list = list.child(row(
                            "sg-s-partner".into(),
                            icon(IconName::Users),
                            t!("search.messages_from", name = self.user_name(&partner.id)).into(),
                            format!("from:{}", partner.username),
                            SearchPick::Insert(format!("from:{}", partner.username)),
                            cx,
                        ))
                    }
                    None if !c.channel.is_group() => {
                        list = list.child(row(
                            "sg-s-here".into(),
                            icon(IconName::Hash),
                            t!("search.in_channel", channel = self.channel_title(&c.channel)).into(),
                            format!("in:{}", c.channel.name),
                            SearchPick::Insert(format!("in:{}", c.channel.name)),
                            cx,
                        ))
                    }
                    None => {}
                }
            }
            if let Some(me) = &self.me {
                list = list.child(row(
                    "sg-s-mine".into(),
                    icon(IconName::Pencil),
                    t!("search.my_messages").into(),
                    format!("from:{}", me.username),
                    SearchPick::Insert(format!("from:{}", me.username)),
                    cx,
                ));
            }
            let today = chrono::Local::now().date_naive();
            list = list
                .child(row(
                    "sg-s-today".into(),
                    icon(IconName::Clock),
                    t!("dates.today").into(),
                    format!("on:{today}"),
                    SearchPick::Insert(format!("on:{today}")),
                    cx,
                ))
                .child(row(
                    "sg-s-week".into(),
                    icon(IconName::Clock),
                    t!("search.last_7_days").into(),
                    format!("after:{}", today - chrono::Duration::days(8)),
                    SearchPick::Insert(format!("after:{}", today - chrono::Duration::days(8))),
                    cx,
                ));

            // Étiquettes vues récemment dans le canal : un clic les recherche.
            let tags = self.recent_hashtags();
            if !tags.is_empty() {
                list = list.child(section(t!("search.channel_hashtags").into())).child(
                    h_flex().flex_wrap().gap_1p5().px_2().pb_1().children(tags.into_iter().take(8).map(|tag| {
                        let terms = format!("#{tag}");
                        div()
                            .id(SharedString::from(format!("sg-tag-{tag}")))
                            .px_2()
                            .py_0p5()
                            .rounded_full()
                            .bg(p.link.opacity(0.12))
                            .text_color(p.link)
                            .caption_size()
                            .font_semibold()
                            .cursor_pointer()
                            .child(terms.clone())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.search_for(terms.clone(), window, cx);
                                    window.blur(cx);
                                }),
                            )
                    })),
                );
            }

            // Recherches récentes.
            if !self.settings.recent_searches.is_empty() {
                list = list.child(
                    h_flex().child(section(t!("search.recent").into())).child(div().flex_1()).child(
                        div()
                            .id("sg-forget")
                            .px_2()
                            .pt_2()
                            .caption_size()
                            .text_color(p.link)
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .child(t!("search.clear"))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.forget_searches(cx);
                                }),
                            ),
                    ),
                );
                for (i, terms) in self.settings.recent_searches.clone().into_iter().enumerate() {
                    list = list.child(row(
                        format!("sg-r-{i}"),
                        icon(IconName::Clock),
                        terms.clone(),
                        String::new(),
                        SearchPick::Run(terms),
                        cx,
                    ));
                }
            }
        }

        let compact = self.side.is_some() || self.thread.is_some();
        v_flex()
            .id("search-dropdown")
            .occlude()
            .absolute()
            .top(px(38.))
            .right_0()
            .w(px(380.))
            .max_h(px(520.))
            .overflow_y_scroll()
            .rounded(px(10.))
            .border_1()
            .border_color(p.border())
            .bg(p.center_bg)
            .text_color(p.center_color)
            .shadow_lg()
            .when(compact, |el| {
                el.child(
                    div().p_2().border_b_1().border_color(p.border()).child(
                        Input::new(&self.search_input)
                            .small()
                            .prefix(Icon::new(IconName::Search).size(px(14.)).text_color(p.muted()))
                            .cleanable(true),
                    ),
                )
            })
            .child(list)
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(p.border())
                    .caption_size()
                    .text_color(p.muted())
                    .child(t!("search.syntax_hint")),
            )
            .into_any_element()
    }

    /// Étiquettes des messages chargés du canal, les plus récentes d'abord.
    fn recent_hashtags(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for view in self.posts.iter().rev() {
            for tag in markdown::hashtags(&view.post.message) {
                if !out.iter().any(|t| t.eq_ignore_ascii_case(&tag)) {
                    out.push(tag);
                }
            }
            if out.len() >= 12 {
                break;
            }
        }
        out
    }

    /// Fichiers du canal : recherche du serveur et messages connus, sans doublon.
    fn channel_file_list(&self) -> Vec<FileInfo> {
        let Some(channel_id) = &self.channel_id else { return Vec::new() };
        let mut files: Vec<FileInfo> = self.channel_files.get(channel_id).cloned().unwrap_or_default();
        for view in &self.posts {
            for f in &view.post.metadata.files {
                if !files.iter().any(|g| g.id == f.id) {
                    let mut f = f.clone();
                    f.post_id = view.post.id.clone();
                    f.channel_id = view.post.channel_id.clone();
                    f.user_id = view.post.user_id.clone();
                    f.create_at = view.post.create_at;
                    files.push(f);
                }
            }
        }
        files.sort_by_key(|x| std::cmp::Reverse(x.create_at));
        files
    }

    /// Liens du canal, du plus récent au plus ancien : messages affichés et
    /// historique parcouru pour l'onglet (avec le titre de leur aperçu).
    pub(crate) fn channel_links(&self) -> Vec<ChannelLink> {
        let history = self.channel_id.as_ref().and_then(|id| self.link_history.get(id));
        let mut posts: Vec<&Post> = self.posts.iter().map(|v| &v.post).collect();
        posts.extend(history.iter().flat_map(|h| h.posts.iter()));
        posts.sort_by_key(|p| std::cmp::Reverse(p.create_at));
        let mut out: Vec<ChannelLink> = Vec::new();
        for post in posts {
            let titles: HashMap<String, String> = post
                .metadata
                .embeds
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| {
                    let url = e.get("url")?.as_str()?.to_string();
                    let title = e.pointer("/data/title").and_then(|t| t.as_str()).unwrap_or_default().to_string();
                    Some((url, title))
                })
                .collect();
            for url in extract_urls(&post.message) {
                if out.iter().any(|l| l.url == url) {
                    continue;
                }
                let title = titles.get(&url).cloned().filter(|t| !t.is_empty());
                out.push(ChannelLink { title, url, user_id: post.user_id.clone(), at: post.create_at });
            }
        }
        out
    }

    /// Panneau « Fichiers » : onglets Médias, Fichiers, Liens.
    fn render_files_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let entity = cx.entity();
        // Filtre : nom du fichier, adresse ou titre du lien.
        let needle = crate::fuzzy::fold(self.files_filter.read(cx).value().trim());
        let keep = |text: &str| needle.is_empty() || crate::fuzzy::fold(text).contains(&needle);
        let files: Vec<FileInfo> = self.channel_file_list().into_iter().filter(|f| keep(&f.name)).collect();
        let (media, documents): (Vec<FileInfo>, Vec<FileInfo>) =
            files.into_iter().partition(|f| f.is_image() || f.is_video());
        let links: Vec<ChannelLink> = self
            .channel_links()
            .into_iter()
            .filter(|l| keep(&format!("{} {}", l.url, l.title.as_deref().unwrap_or_default())))
            .collect();
        let loaded = self.channel_id.as_ref().is_some_and(|id| self.channel_files.contains_key(id));
        let link_history = self.channel_id.as_ref().and_then(|id| self.link_history.get(id));

        let tab = |t: FilesTab, label: SharedString, count: usize, cx: &mut Context<Self>| {
            let active = self.files_tab == t;
            h_flex()
                .id(SharedString::from(format!("ftab-{t:?}")))
                .gap_1p5()
                .px_3()
                .py_2()
                .cursor_pointer()
                .border_b_2()
                .border_color(if active { p.button_bg } else { transparent_black() })
                .secondary_size()
                .when(active, |el| el.font_semibold())
                .when(!active, |el| el.text_color(p.muted()).hover(|s| s.text_color(p.center_color)))
                .child(label)
                .child(
                    div()
                        .px_1p5()
                        .rounded_full()
                        .caption_size()
                        .bg(p.center_color.opacity(0.08))
                        .child(count.to_string()),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set_files_tab(t, cx)))
        };
        let tabs = h_flex()
            .px_3()
            .border_b_1()
            .border_color(p.border())
            .child(tab(FilesTab::Media, t!("files.tab_media").into(), media.len(), cx))
            .child(tab(FilesTab::Documents, t!("panels.files").into(), documents.len(), cx))
            .child(tab(FilesTab::Links, t!("files.tab_links").into(), links.len(), cx));
        let search = div().px_4().py_2().border_b_1().border_color(p.border()).child(
            Input::new(&self.files_filter)
                .small()
                .prefix(Icon::new(IconName::Search).size(px(13.)).text_color(p.muted()))
                .cleanable(true),
        );

        let empty = |text: SharedString| div().p_5().text_color(p.muted()).child(text).into_any_element();
        let meta = |user_id: &str, at: i64| format!("{} · {}", self.user_name(user_id), day_label_inline(at));

        let body: AnyElement = match self.files_tab {
            FilesTab::Media if media.is_empty() => {
                empty(if loaded { t!("files.no_media") } else { t!("common.loading") }.into())
            }
            FilesTab::Media => {
                // Galerie justifiée : chaque ligne remplit la largeur, les images
                // gardent leurs proportions (rien n'est rogné), groupées par mois.
                let mut gallery = v_flex().gap_1p5();
                let mut month = String::new();
                let mut group: Vec<FileInfo> = Vec::new();
                let flush = |gallery: Div, title: &str, group: &mut Vec<FileInfo>, cx: &mut Context<Self>| {
                    if group.is_empty() {
                        return gallery;
                    }
                    let gallery = gallery.child(
                        div()
                            .pt_2()
                            .pb_0p5()
                            .caption_size()
                            .font_semibold()
                            .text_color(p.muted())
                            .child(title.to_string()),
                    );
                    let rows = justify_rows(group, MEDIA_ROW_WIDTH, MEDIA_ROW_HEIGHT, 6.);
                    group.clear();
                    gallery.children(rows.into_iter().map(|row| {
                        h_flex().gap(px(6.)).children(row.into_iter().map(|(f, w, h)| self.media_tile(f, w, h, cx)))
                    }))
                };
                for f in media {
                    let m = month_label(f.create_at);
                    if m != month {
                        gallery = flush(gallery, &month, &mut group, cx);
                        month = m;
                    }
                    group.push(f);
                }
                gallery = flush(gallery, &month, &mut group, cx);
                div()
                    .id("media-grid")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_3()
                    .pb_3()
                    .child(gallery)
                    .into_any_element()
            }
            FilesTab::Documents if documents.is_empty() => {
                empty(if loaded { t!("files.no_files") } else { t!("common.loading") }.into())
            }
            FilesTab::Documents => v_flex()
                .id("docs-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(documents.into_iter().map(|f| {
                    let (e1, e2, f1, f2) = (entity.clone(), entity.clone(), f.clone(), f.clone());
                    h_flex()
                        .id(SharedString::from(format!("doc-{}", f.id)))
                        .gap_3()
                        .px_4()
                        .py_2p5()
                        .hover(|s| s.bg(p.hover()))
                        .child(div().text_size(px(24.)).child(file_icon(&f.extension)))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().secondary_size().font_semibold().child(f.name.clone()))
                                .child(div().truncate().caption_size().text_color(p.muted()).child(format!(
                                    "{} · {}",
                                    f.human_size(),
                                    meta(&f.user_id, f.create_at)
                                ))),
                        )
                        .child(
                            Button::new(SharedString::from(format!("doc-open-{}", f.id)))
                                .icon(Icon::new(IconName::ExternalLink))
                                .ghost()
                                .small()
                                .accessibility_label(t!("common.open"))
                                .tooltip(t!("common.open"))
                                .on_click(move |_, window, cx| {
                                    let file = f1.clone();
                                    e1.update(cx, |this, cx| this.open_file(file, window, cx));
                                }),
                        )
                        .child(
                            Button::new(SharedString::from(format!("doc-dl-{}", f.id)))
                                .icon(Icon::new(IconName::Download))
                                .ghost()
                                .small()
                                .accessibility_label(t!("common.download"))
                                .tooltip(t!("common.download"))
                                .on_click(move |_, _, cx| {
                                    let file = f2.clone();
                                    e2.update(cx, |this, cx| this.download(file, false, cx));
                                }),
                        )
                }))
                .into_any_element(),
            FilesTab::Links if links.is_empty() && link_history.is_some_and(|h| h.loading) => {
                empty(t!("files.loading_links").into())
            }
            FilesTab::Links if links.is_empty() => empty(t!("files.no_links").into()),
            FilesTab::Links => v_flex()
                .id("links-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(links.into_iter().enumerate().map(|(i, l)| {
                    let domain = l
                        .url
                        .split("://")
                        .nth(1)
                        .and_then(|r| r.split('/').next())
                        .unwrap_or(&l.url)
                        .trim_start_matches("www.")
                        .to_string();
                    let url = l.url.clone();
                    h_flex()
                        .id(SharedString::from(format!("link-{i}")))
                        .gap_3()
                        .px_4()
                        .py_2p5()
                        .cursor_pointer()
                        .hover(|s| s.bg(p.hover()))
                        .child(
                            div()
                                .flex_none()
                                .size(px(32.))
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(p.link.opacity(0.12))
                                .text_color(p.link)
                                .child(Icon::new(IconName::Link2).size(px(16.))),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .secondary_size()
                                        .font_semibold()
                                        .child(l.title.clone().unwrap_or(domain.clone())),
                                )
                                .child(div().truncate().caption_size().text_color(p.link).child(l.url.clone()))
                                .child(
                                    div().truncate().caption_size().text_color(p.muted()).child(meta(&l.user_id, l.at)),
                                ),
                        )
                        .on_click(move |_, _, cx| open_link(&url, cx))
                }))
                // Plus anciens : on remonte encore l'historique.
                .when_some(link_history.filter(|h| h.loading || h.next_page.is_some()), |el, h| {
                    el.child(
                        h_flex().justify_center().py_3().child(
                            Button::new("older-links")
                                .label(if h.loading { t!("files.loading_links") } else { t!("files.older_links") })
                                .small()
                                .ghost()
                                .disabled(h.loading)
                                .on_click(cx.listener(|this, _, _, cx| this.more_links(cx))),
                        ),
                    )
                })
                .into_any_element(),
        };
        v_flex().flex_1().min_h_0().child(tabs).child(search).child(body).into_any_element()
    }

    /// A channel's badge: its kind as a symbol (public, private, group) on a
    /// light tint of the channel's own colour. `surface` is the colour behind
    /// the badge, which decides how the symbol is inked.
    fn channel_badge(&self, channel: &Channel, size: f32, surface: Hsla) -> AnyElement {
        let (tint, ink) = badge_colors(&channel.name, surface);
        let symbol = match channel.kind.as_str() {
            "P" => IconName::Lock,
            "G" => IconName::Users,
            _ => IconName::Hash,
        };
        div()
            .size(px(size))
            .flex_none()
            .rounded(px((size * 0.28).round()))
            .flex()
            .items_center()
            .justify_center()
            .bg(tint)
            .child(Icon::new(symbol).size(px((size * 0.62).round().max(10.))).text_color(ink))
            .into_any_element()
    }

    /// Pastille d'un canal connu, sinon le « # » habituel.
    fn channel_badge_by_id(&self, channel_id: &str, size: f32) -> AnyElement {
        match self.channels.get(channel_id) {
            Some(c) if c.channel.direct_partner(self.me_id()).is_none() => {
                self.channel_badge(&c.channel, size, self.palette.center_bg)
            }
            _ => Icon::new(IconName::Hash).size(px(12.)).into_any_element(),
        }
    }

    /// Vignette d'image ou de vidéo, aux proportions du fichier ; nom au survol.
    fn media_tile(&self, f: FileInfo, w: f32, h: f32, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let entity = cx.entity();
        let face: AnyElement = match self.previews.get(&f.id) {
            Some(image) if f.is_image() => img(image.clone())
                .id(SharedString::from(format!("tile-{}", f.id)))
                .size_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            _ => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(26.))
                .child(file_icon(&f.extension))
                .into_any_element(),
        };
        let group = SharedString::from(format!("media-g-{}", f.id));
        let name = f.name.clone();
        div()
            .id(SharedString::from(format!("media-{}", f.id)))
            .group(group.clone())
            .relative()
            .w(px(w))
            .h(px(h))
            .flex_none()
            .rounded(px(6.))
            .overflow_hidden()
            .bg(p.center_color.opacity(0.06))
            .cursor_pointer()
            .child(face)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .px_2()
                    .pt_4()
                    .pb_1()
                    .invisible()
                    .group_hover(group, |s| s.visible())
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(black().opacity(0.0), 0.),
                        linear_color_stop(black().opacity(0.65), 1.),
                    ))
                    .text_color(white())
                    .caption_size()
                    .child(div().truncate().child(name)),
            )
            .on_click(move |_, window, cx| {
                let file = f.clone();
                entity.update(cx, |this, cx| this.open_file(file, window, cx));
            })
            .into_any_element()
    }

    /// Carte de l'équipe : logo, nom, type, membres, description (modifiable).
    fn render_team_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editing = self.team_card?;
        let team = self.team_id.as_ref().and_then(|id| self.teams.iter().find(|t| &t.id == id))?;
        let p = self.palette;
        let info = self.team_info.get(&team.id).copied();
        let initials: String = team
            .display_name
            .split_whitespace()
            .filter_map(|w| w.chars().next())
            .take(2)
            .collect::<String>()
            .to_uppercase();
        let logo: AnyElement = match self.team_icons.get(&team.id) {
            Some(icon) => div()
                .size(px(64.))
                .rounded(px(16.))
                .bg(white())
                .p(px(6.))
                .child(img(icon.clone()).size_full().object_fit(ObjectFit::Contain))
                .into_any_element(),
            None => div()
                .size(px(64.))
                .rounded(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .bg(linear_gradient(135., linear_color_stop(p.button_bg, 0.), linear_color_stop(p.brand, 1.)))
                .text_color(white())
                .text_size(px(24.))
                .font_bold()
                .child(initials)
                .into_any_element(),
        };
        let kind = if team.team_type == "O" { t!("team.open") } else { t!("team.invite_only") };
        let members = match info {
            Some(i) if i.total == 1 => t!("team.members.one", active = i.active).to_string(),
            Some(i) => t!("team.members.other", count = i.total, active = i.active).to_string(),
            None => t!("common.loading").to_string(),
        };
        let since =
            (team.create_at > 0).then(|| t!("team.created", day = day_label_inline(team.create_at)).to_string());
        let admin = info.is_some_and(|i| i.admin);
        let description: AnyElement = if editing {
            v_flex()
                .gap_2()
                .child(Input::new(&self.team_desc_input))
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(Button::new("team-desc-cancel").label(t!("common.cancel")).ghost().small().on_click(
                            cx.listener(|this, _, _, cx| {
                                this.team_card = Some(false);
                                cx.notify();
                            }),
                        ))
                        .child(
                            Button::new("team-desc-save")
                                .label(t!("common.save"))
                                .primary()
                                .small()
                                .on_click(cx.listener(|this, _, _, cx| this.save_team_description(cx))),
                        ),
                )
                .into_any_element()
        } else {
            h_flex()
                .items_start()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .secondary_size()
                        .when(team.description.is_empty(), |d| d.italic().text_color(p.muted()))
                        .child(if team.description.is_empty() {
                            t!("common.no_description").to_string()
                        } else {
                            team.description.clone()
                        }),
                )
                .when(admin, |el| {
                    el.child(
                        Button::new("team-desc-edit")
                            .icon(Icon::new(IconName::PencilLine))
                            .ghost()
                            .xsmall()
                            .accessibility_label(t!("team.edit_description"))
                            .tooltip(t!("team.edit_description"))
                            .on_click(cx.listener(|this, _, window, cx| this.edit_team_description(window, cx))),
                    )
                })
                .into_any_element()
        };
        let left = TEAM_BAR_WIDTH + 10.;
        Some(
            div()
                .id("team-backdrop")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_team_card(cx)))
                .child(
                    v_flex()
                        .id("team-card")
                        .occlude()
                        .absolute()
                        .left(px(left))
                        .top(px(56.))
                        .w(px(340.))
                        .rounded(px(14.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(p.border())
                        .bg(p.center_bg)
                        .text_color(p.center_color)
                        .shadow_xl()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(div().h(px(64.)).bg(linear_gradient(
                            120.,
                            linear_color_stop(p.brand, 0.),
                            linear_color_stop(p.button_bg, 1.),
                        )))
                        .child(
                            v_flex()
                                .px_5()
                                .pb_5()
                                .gap_3()
                                .child(
                                    div()
                                        .mt(-px(36.))
                                        .p(px(4.))
                                        .rounded(px(19.))
                                        .bg(p.center_bg)
                                        .w(px(72.))
                                        .child(logo),
                                )
                                .child(
                                    v_flex()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .title_size()
                                                .font_bold()
                                                .title_font()
                                                .child(team.display_name.clone()),
                                        )
                                        .child(div().secondary_size().text_color(p.muted()).child(kind)),
                                )
                                .child(
                                    v_flex()
                                        .gap_2()
                                        .pt_3()
                                        .child(
                                            h_flex()
                                                .gap_2()
                                                .secondary_size()
                                                .child(Icon::new(IconName::Users).size(px(15.)).text_color(p.muted()))
                                                .child(members),
                                        )
                                        .when_some(since, |el, since| {
                                            el.child(
                                                h_flex()
                                                    .gap_2()
                                                    .secondary_size()
                                                    .child(
                                                        Icon::new(IconName::Clock).size(px(15.)).text_color(p.muted()),
                                                    )
                                                    .child(since),
                                            )
                                        }),
                                )
                                .child(
                                    v_flex()
                                        .gap_1()
                                        .child(
                                            div()
                                                .caption_size()
                                                .font_semibold()
                                                .text_color(p.muted())
                                                .child(t!("common.description")),
                                        )
                                        .child(description),
                                ),
                        )
                        .child(self.render_team_actions(&team.id, admin, cx)),
                )
                .into_any_element(),
        )
    }

    /// Panneau du canal : pastille, nom, type, membres, création, description
    /// et en-tête (modifiables), actions rapides.
    fn render_channel_info(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editing = self.channel_editing;
        let id = self.channel_id.clone()?;
        let state = self.channels.get(&id)?;
        let channel = &state.channel;
        let p = self.palette;
        let kind = if channel.kind == "P" { t!("channel_card.private") } else { t!("channel_card.public") };
        let members = match self.members.get(&id) {
            Some((_, 1)) => t!("channel_card.members.one").to_string(),
            Some((_, total)) => t!("channel_card.members.other", count = total).to_string(),
            None => t!("channel_card.members_loading").to_string(),
        };
        let since = (channel.create_at > 0)
            .then(|| t!("channel_card.created", day = day_label_inline(channel.create_at)).to_string());
        let favorite = self.is_favorite(&id);
        let section = |title: SharedString| div().caption_size().font_semibold().text_color(p.muted()).child(title);
        // Markdown rendu (liens cliquables), ou une invite si vide.
        let entity = cx.entity();
        let text_or = |key: &str, text: &str, empty: SharedString| {
            let id = SharedString::from(format!("ch-info-{key}"));
            div().min_w_0().secondary_size().when(text.is_empty(), |d| d.italic().text_color(p.muted())).child(
                if text.is_empty() {
                    empty.into_any_element()
                } else {
                    TextView::markdown(id, markdown::prepare(text))
                        .on_link_click(external_link_click(entity.clone()))
                        .into_any_element()
                },
            )
        };
        let details: AnyElement = if editing {
            v_flex()
                .gap_2()
                .child(section(t!("common.description").into()))
                .child(Input::new(&self.channel_purpose_input))
                .child(section(t!("channel_card.header").into()))
                .child(Input::new(&self.channel_header_input))
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(Button::new("ch-card-cancel").label(t!("common.cancel")).ghost().small().on_click(
                            cx.listener(|this, _, _, cx| {
                                this.channel_editing = false;
                                cx.notify();
                            }),
                        ))
                        .child(
                            Button::new("ch-card-save")
                                .label(t!("common.save"))
                                .primary()
                                .small()
                                .on_click(cx.listener(|this, _, _, cx| this.save_channel_card(cx))),
                        ),
                )
                .into_any_element()
        } else {
            v_flex()
                .gap_3()
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            h_flex().child(div().flex_1().child(section(t!("common.description").into()))).child(
                                Button::new("ch-card-edit")
                                    .icon(Icon::new(IconName::PencilLine))
                                    .ghost()
                                    .xsmall()
                                    .accessibility_label(t!("channel_card.edit"))
                                    .tooltip(t!("channel_card.edit"))
                                    .on_click(cx.listener(|this, _, window, cx| this.edit_channel_card(window, cx))),
                            ),
                        )
                        .child(text_or("purpose", &channel.purpose, t!("common.no_description").into())),
                )
                .child(v_flex().gap_1().child(section(t!("channel_card.header").into())).child(text_or(
                    "header",
                    &channel.header,
                    t!("channel_card.no_header").into(),
                )))
                .into_any_element()
        };
        let (fav_id, mute_id, link_id, add_id) = (id.clone(), id.clone(), id.clone(), id.clone());
        let action = |key: &'static str, icon: IconName, label: SharedString| {
            v_flex()
                .id(key)
                .flex_1()
                .items_center()
                .gap_1()
                .py_2()
                .rounded(px(8.))
                .cursor_pointer()
                .caption_size()
                .text_color(p.center_color)
                .hover(|s| s.bg(p.hover()))
                .child(Icon::new(icon).size(px(17.)).text_color(p.button_bg))
                .child(label)
        };
        Some(
            v_flex()
                .id("channel-info")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(div().h(px(56.)).bg(linear_gradient(
                    120.,
                    linear_color_stop(badge_color(&channel.name), 0.),
                    linear_color_stop(p.brand, 1.),
                )))
                .child(
                    v_flex()
                        .px_5()
                        .pb_4()
                        .gap_3()
                        .child(
                            div()
                                .mt(-px(30.))
                                .p(px(4.))
                                .rounded(px(14.))
                                .bg(p.center_bg)
                                .w(px(60.))
                                .child(self.channel_badge(channel, 52., p.center_bg)),
                        )
                        .child(
                            v_flex()
                                .gap_0p5()
                                .child(div().title_size().font_bold().title_font().child(self.channel_title(channel)))
                                .child(
                                    div()
                                        .secondary_size()
                                        .text_color(p.muted())
                                        .child(format!("{kind} · ~{}", channel.name)),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_4()
                                .secondary_size()
                                .child(
                                    h_flex()
                                        .gap_1p5()
                                        .child(Icon::new(IconName::Users).size(px(15.)).text_color(p.muted()))
                                        .child(members),
                                )
                                .when_some(since, |el, since| {
                                    el.child(
                                        h_flex()
                                            .gap_1p5()
                                            .child(Icon::new(IconName::Clock).size(px(15.)).text_color(p.muted()))
                                            .child(since),
                                    )
                                }),
                        )
                        .child(div().pt_3().child(details))
                        .child(
                            h_flex()
                                .gap_1()
                                .pt_2()
                                .child(
                                    action(
                                        "ch-card-fav",
                                        IconName::Star,
                                        if favorite {
                                            t!("channel_menu.unfavorite")
                                        } else {
                                            t!("channel_card.favorite")
                                        }
                                        .into(),
                                    )
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.toggle_favorite(fav_id.clone(), cx)),
                                    ),
                                )
                                .child(
                                    action(
                                        "ch-card-mute",
                                        if state.muted { IconName::Bell } else { IconName::BellOff },
                                        if state.muted { t!("channel_card.unmute") } else { t!("channel_card.mute") }
                                            .into(),
                                    )
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.toggle_muted(mute_id.clone(), cx)),
                                    ),
                                )
                                .child(
                                    action("ch-card-link", IconName::Link, t!("channel_menu.copy_link").into())
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| this.copy_channel_link(&link_id, cx)),
                                        ),
                                )
                                .child(action("ch-card-add", IconName::UserPlus, t!("common.add").into()).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        this.close_channel_card(cx);
                                        this.open_add_members(add_id.clone(), window, cx)
                                    }),
                                )),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Fenêtre du bouton « + » : canal (nom, description, public/privé),
    /// catégorie (nom) ou invitation (adresses).
    fn render_create(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let kind = self.create?;
        let p = self.palette;
        let (title, icon, action) = match kind {
            super::CreateKind::Channel => (t!("create.channel_title"), IconName::Hash, t!("create.channel_submit")),
            super::CreateKind::Category => {
                (t!("create.category_title"), IconName::FolderPlus, t!("create.category_submit"))
            }
            super::CreateKind::Invite => (t!("create.invite_title"), IconName::UserPlus, t!("create.invite_submit")),
        };
        let label = |t: SharedString| div().caption_size().font_semibold().text_color(p.muted()).child(t);
        let choice = |id: &'static str, on: bool, icon: IconName, t: SharedString, hint: SharedString| {
            h_flex()
                .id(id)
                .flex_1()
                .gap_2()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(if on { p.button_bg } else { p.border() })
                .when(on, |el| el.bg(p.button_bg.opacity(0.08)))
                .cursor_pointer()
                .child(Icon::new(icon).size(px(16.)).text_color(if on { p.button_bg } else { p.muted() }))
                .child(
                    v_flex()
                        .child(div().secondary_size().font_semibold().child(t))
                        .child(div().caption_size().text_color(p.muted()).child(hint)),
                )
        };
        let name = self.channel_slug_preview(cx);
        Some(
            div()
                .id("create-backdrop")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(black().opacity(0.35))
                .flex()
                .justify_center()
                .items_start()
                .pt(px(110.))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_create(cx)))
                .child(
                    v_flex()
                        .id("create")
                        .occlude()
                        .w(px(460.))
                        .gap_3()
                        .p_5()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(p.border())
                        .bg(p.center_bg)
                        .text_color(p.center_color)
                        .shadow_xl()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            h_flex()
                                .gap_2()
                                .child(Icon::new(icon).size(px(18.)).text_color(p.button_bg))
                                .child(div().flex_1().title_size().font_bold().title_font().child(title))
                                .child(
                                    Button::new("create-close")
                                        .icon(Icon::new(IconName::X))
                                        .ghost()
                                        .small()
                                        .on_click(cx.listener(|this, _, _, cx| this.close_create(cx))),
                                ),
                        )
                        .child(
                            v_flex()
                                .gap_1()
                                .child(label(
                                    match kind {
                                        super::CreateKind::Invite => t!("create.emails_label"),
                                        _ => t!("create.name_label"),
                                    }
                                    .into(),
                                ))
                                .child(Input::new(&self.create_name_input))
                                .when(kind == super::CreateKind::Channel && !name.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .caption_size()
                                            .text_color(p.muted())
                                            .child(t!("create.link_preview", name = name)),
                                    )
                                }),
                        )
                        .when(kind == super::CreateKind::Channel, |el| {
                            el.child(
                                v_flex()
                                    .gap_1()
                                    .child(label(t!("common.description").into()))
                                    .child(Input::new(&self.create_purpose_input)),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        choice(
                                            "create-public",
                                            !self.create_private,
                                            IconName::Hash,
                                            t!("create.public").into(),
                                            t!("create.public_hint").into(),
                                        )
                                        .on_click(cx.listener(
                                            |this, _, _, cx| {
                                                this.create_private = false;
                                                cx.notify();
                                            },
                                        )),
                                    )
                                    .child(
                                        choice(
                                            "create-private",
                                            self.create_private,
                                            IconName::Lock,
                                            t!("create.private").into(),
                                            t!("create.private_hint").into(),
                                        )
                                        .on_click(cx.listener(
                                            |this, _, _, cx| {
                                                this.create_private = true;
                                                cx.notify();
                                            },
                                        )),
                                    ),
                            )
                        })
                        .when(kind == super::CreateKind::Invite, |el| {
                            el.child(div().caption_size().text_color(p.muted()).child(t!("create.invite_hint")))
                        })
                        .child(
                            h_flex()
                                .gap_2()
                                .justify_end()
                                .child(
                                    Button::new("create-cancel")
                                        .label(t!("common.cancel"))
                                        .ghost()
                                        .on_click(cx.listener(|this, _, _, cx| this.close_create(cx))),
                                )
                                .child(
                                    Button::new("create-submit")
                                        .label(action)
                                        .primary()
                                        .on_click(cx.listener(|this, _, _, cx| this.submit_create(cx))),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn channel_slug_preview(&self, cx: &App) -> String {
        let name = self.create_name_input.read(cx).value().trim().to_string();
        if name.is_empty() { String::new() } else { super::channel_slug(&name) }
    }

    /// Fenêtre « Ajouter des membres » : recherche dans l'équipe, ajout un par un.
    fn render_add_members(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let add = self.add_members.as_ref()?;
        let p = self.palette;
        let title = self.channels.get(&add.channel_id).map(|c| self.channel_title(&c.channel)).unwrap_or_default();
        let body: AnyElement = match &add.results {
            None => div().p_4().text_color(p.muted()).child(t!("members.searching")).into_any_element(),
            Some(users) if users.is_empty() => {
                div().p_4().text_color(p.muted()).child(t!("members.nobody_to_add")).into_any_element()
            }
            Some(users) => v_flex()
                .id("add-members-list")
                .max_h(px(360.))
                .overflow_y_scroll()
                .py_1()
                .children(users.iter().map(|u| {
                    let added = add.added.contains(&u.id);
                    let uid = u.id.clone();
                    h_flex()
                        .gap_3()
                        .px_4()
                        .py_2()
                        .hover(|s| s.bg(p.hover()))
                        .child(self.avatar(&u.id, 32., p.center_bg))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().secondary_size().font_semibold().child(self.user_name(&u.id)))
                                .child(
                                    div()
                                        .truncate()
                                        .caption_size()
                                        .text_color(p.muted())
                                        .child(format!("@{}", u.username)),
                                ),
                        )
                        .child(if added {
                            h_flex()
                                .gap_1()
                                .secondary_size()
                                .text_color(p.online)
                                .child(Icon::new(IconName::CircleCheck).size(px(15.)))
                                .child(t!("members.added"))
                                .into_any_element()
                        } else {
                            Button::new(SharedString::from(format!("add-{}", u.id)))
                                .icon(Icon::new(IconName::UserPlus))
                                .label(t!("common.add"))
                                .small()
                                .primary()
                                .on_click(cx.listener(move |this, _, _, cx| this.add_member(uid.clone(), cx)))
                                .into_any_element()
                        })
                }))
                .into_any_element(),
        };
        Some(
            div()
                .id("add-members-backdrop")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(black().opacity(0.35))
                .flex()
                .justify_center()
                .items_start()
                .pt(px(110.))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_add_members(cx)))
                .child(
                    v_flex()
                        .id("add-members")
                        .occlude()
                        .w(px(460.))
                        .rounded(px(12.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(p.border())
                        .bg(p.center_bg)
                        .text_color(p.center_color)
                        .shadow_xl()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            h_flex()
                                .px_4()
                                .pt_4()
                                .pb_2()
                                .gap_2()
                                .child(Icon::new(IconName::UserPlus).size(px(18.)).text_color(p.button_bg))
                                .child(
                                    div()
                                        .flex_1()
                                        .title_size()
                                        .font_bold()
                                        .title_font()
                                        .child(t!("members.add_to", channel = title)),
                                )
                                .child(
                                    Button::new("add-members-close")
                                        .icon(Icon::new(IconName::X))
                                        .ghost()
                                        .small()
                                        .on_click(cx.listener(|this, _, _, cx| this.close_add_members(cx))),
                                ),
                        )
                        .child(
                            div().px_4().pb_3().border_b_1().border_color(p.border()).child(
                                Input::new(&self.member_search_input)
                                    .prefix(Icon::new(IconName::Search).size(px(14.)).text_color(p.muted()))
                                    .cleanable(true),
                            ),
                        )
                        .child(body),
                )
                .into_any_element(),
        )
    }

    /// Sélecteur de canaux (Ctrl+K).
    fn render_switcher(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let selected = self.switcher?;
        let p = self.palette;
        let matches = self.switcher_matches(cx);
        let rows = matches.iter().enumerate().filter_map(|(i, id)| {
            let state = self.channels.get(id)?;
            let channel = &state.channel;
            let icon: AnyElement = match channel.direct_partner(self.me_id()) {
                Some(partner) => self.avatar(&partner, 22., p.center_bg).into_any_element(),
                None => self.channel_badge(channel, 22., p.center_bg),
            };
            // A person listed by username also shows their name.
            let title = self.channel_title(channel);
            let partner = channel.direct_partner(self.me_id());
            let name = partner.and_then(|id| self.users.get(&id)).and_then(|u| super::other_name(u, &title));
            let id = id.clone();
            Some(
                h_flex()
                    .id(SharedString::from(format!("sw-{i}")))
                    .gap_3()
                    .px_4()
                    .py_2()
                    .cursor_pointer()
                    .when(i == selected, |el| el.bg(p.button_bg.opacity(0.16)))
                    .hover(|s| s.bg(p.button_bg.opacity(0.08)))
                    .child(div().w(px(22.)).flex().justify_center().child(icon))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .max_w_full()
                                    .truncate()
                                    .when(state.shows_unread(), |el| el.font_bold())
                                    .child(title),
                            )
                            .when_some(name, |el, name| {
                                el.child(div().min_w_0().truncate().secondary_size().text_color(p.muted()).child(name))
                            }),
                    )
                    .when(state.mentions > 0, |el| {
                        el.child(
                            div()
                                .px_1p5()
                                .rounded_full()
                                .caption_size()
                                .font_bold()
                                .bg(p.mention_bg)
                                .text_color(p.mention_color)
                                .child(state.mentions.to_string()),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.switcher = None;
                        this.select_channel(id.clone(), cx);
                        this.focus_composer(window, cx);
                    })),
            )
        });
        let empty = matches.is_empty();
        Some(
            div()
                .id("switcher-backdrop")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .bg(black().opacity(0.4))
                .flex()
                .justify_center()
                // Sans cela, la fenêtre s'étirerait jusqu'à sa hauteur maximale.
                .items_start()
                .pt(px(110.))
                .on_click(cx.listener(|this, _, window, cx| this.close_switcher(window, cx)))
                .child(
                    v_flex()
                        .id("switcher")
                        .w(px(580.))
                        .max_h(px(520.))
                        .rounded(px(10.))
                        .bg(p.center_bg)
                        .text_color(p.center_color)
                        .shadow_lg()
                        .border_1()
                        .border_color(p.border())
                        // Un clic dans la fenêtre ne la ferme pas.
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                            this.switcher_key("up", window, cx);
                            cx.stop_propagation();
                        }))
                        .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                            this.switcher_key("down", window, cx);
                            cx.stop_propagation();
                        }))
                        .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                            this.switcher_key("enter", window, cx);
                            cx.stop_propagation();
                        }))
                        .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                            this.switcher_key("escape", window, cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            div().p_3().child(
                                Input::new(&self.switcher_input)
                                    .large()
                                    .prefix(Icon::new(IconName::Search).text_color(p.muted())),
                            ),
                        )
                        .child(div().h(px(1.)).bg(p.border()))
                        .child(v_flex().py_1().children(rows).when(empty, |el| {
                            el.child(div().px_4().py_3().text_color(p.muted()).child(t!("switcher.no_match")))
                        })),
                )
                .into_any_element(),
        )
    }

    /// Sélecteur d'emojis : recherche, catégories, emojis du serveur.
    fn render_emoji_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.emoji_picker.as_ref()?;
        let p = self.palette;
        const PER_ROW: usize = 9;

        // Lignes : titres de catégorie et rangées d'emojis (nom, caractère ou
        // vide pour un emoji personnalisé).
        enum Row {
            Title(String),
            Emojis(Vec<(String, String)>),
        }
        let query = crate::fuzzy::fold(self.emoji_search.read(cx).value().trim());
        let mut rows: Vec<Row> = Vec::new();
        let push_group = |rows: &mut Vec<Row>, title: &str, list: Vec<(String, String)>| {
            if list.is_empty() {
                return;
            }
            if query.is_empty() {
                rows.push(Row::Title(title.to_string()));
            }
            for chunk in list.chunks(PER_ROW) {
                rows.push(Row::Emojis(chunk.to_vec()));
            }
        };
        let custom: Vec<(String, String)> = {
            let mut names: Vec<&String> = self.custom_emojis.keys().collect();
            names.sort();
            names.into_iter().filter(|n| n.contains(&query)).map(|n| (n.clone(), String::new())).collect()
        };
        if query.is_empty() {
            let recent: Vec<(String, String)> = self
                .recent_emojis
                .iter()
                .map(|n| (n.clone(), if self.custom_emojis.contains_key(n) { String::new() } else { emoji::lookup(n) }))
                .collect();
            push_group(&mut rows, &t!("emoji.recent"), recent);
            push_group(&mut rows, &t!("emoji.custom"), custom);
            for (title, list) in crate::emoji::catalog() {
                push_group(&mut rows, &t!(*title), list.clone());
            }
        } else {
            let mut found = custom;
            for (_, list) in crate::emoji::catalog() {
                found.extend(list.iter().filter(|(name, _)| name.contains(&query)).cloned());
            }
            push_group(&mut rows, "", found);
        }
        let empty = rows.is_empty();
        let rows = Arc::new(rows);
        let entity = cx.entity();
        let customs = self.custom_emojis.clone();
        let list = uniform_list("emoji-rows", rows.len(), move |range, _, _| {
            range
                .map(|ix| match &rows[ix] {
                    Row::Title(t) => div()
                        .h(px(36.))
                        .px_2()
                        .flex()
                        .items_end()
                        .pb_1()
                        .caption_size()
                        .font_semibold()
                        .text_color(p.muted())
                        .child(t.clone())
                        .into_any_element(),
                    Row::Emojis(list) => h_flex()
                        .h(px(36.))
                        .children(list.iter().map(|(name, glyph)| {
                            let (entity, n, g) = (entity.clone(), name.clone(), glyph.clone());
                            let face: AnyElement = if glyph.is_empty() {
                                match customs.get(name) {
                                    Some(image) => img(image.clone()).size(px(24.)).into_any_element(),
                                    None => div().child(format!(":{name}:")).into_any_element(),
                                }
                            } else {
                                emoji_face(glyph, 24.)
                            };
                            div()
                                .id(SharedString::from(format!("em-{name}")))
                                .size(px(36.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .cursor_pointer()
                                .hover(|s| s.bg(p.button_bg.opacity(0.14)))
                                .child(face)
                                .tooltip({
                                    let tip: SharedString = format!(":{name}:").into();
                                    move |window, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                                    }
                                })
                                .on_click(move |_, window, cx| {
                                    entity.update(cx, |this, cx| this.pick_emoji(n.clone(), g.clone(), window, cx))
                                })
                        }))
                        .into_any_element(),
                })
                .collect::<Vec<_>>()
        })
        .flex_1();

        Some(
            div()
                .id("emoji-backdrop")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .on_click(cx.listener(|this, _, window, cx| this.close_emoji_picker(window, cx)))
                .child(
                    v_flex()
                        .id("emoji-picker")
                        .absolute()
                        .right(px(28.))
                        .bottom(px(120.))
                        .w(px(36. * PER_ROW as f32 + 24.))
                        .h(px(400.))
                        .p_3()
                        .gap_2()
                        .rounded(px(10.))
                        .bg(p.center_bg)
                        .text_color(p.center_color)
                        .shadow_lg()
                        .border_1()
                        .border_color(p.border())
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                            this.close_emoji_picker(window, cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            Input::new(&self.emoji_search)
                                .prefix(Icon::new(IconName::Search).size(px(14.)).text_color(p.muted())),
                        )
                        .when(empty, |el| el.child(div().p_2().text_color(p.muted()).child(t!("emoji.no_match"))))
                        .child(list),
                )
                .into_any_element(),
        )
    }

    /// The pictures of the message under the viewer: the one shown stands
    /// out, a click shows another.
    fn render_viewer_strip(&self, viewer: &super::Viewer, cx: &mut Context<Self>) -> impl IntoElement {
        let light = white();
        h_flex().id("viewer-strip").flex_none().justify_center().gap_2().px_6().pb_5().overflow_x_scroll().children(
            viewer.gallery.iter().map(|f| {
                let current = f.id == viewer.file.id;
                let thumb: AnyElement = match self.previews.get(&f.id) {
                    // No id: a GIF stays still here, only the one shown plays.
                    Some(image) => img(image.clone()).size_full().object_fit(ObjectFit::Cover).into_any_element(),
                    None => div().size_full().bg(light.opacity(0.08)).into_any_element(),
                };
                let file = f.clone();
                div()
                    .id(SharedString::from(format!("viewer-thumb-{}", f.id)))
                    .flex_none()
                    .size(px(56.))
                    .rounded(px(6.))
                    .overflow_hidden()
                    .border_2()
                    .border_color(if current { light } else { transparent_black() })
                    .opacity(if current { 1. } else { 0.55 })
                    .cursor_pointer()
                    .hover(|s| s.opacity(1.))
                    .child(thumb)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.viewer_show(file.clone(), cx);
                    }))
            }),
        )
    }

    /// Visionneuse d'images plein écran (Échap ou clic à côté pour fermer).
    fn render_viewer(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let viewer = self.viewer.as_ref()?;
        let file = viewer.file.clone();
        // Place in the gallery and its size, when the message has several pictures.
        let position = viewer.gallery.iter().position(|f| f.id == file.id).map(|ix| (ix, viewer.gallery.len()));
        let light = white();
        let action = |id: &'static str, icon: IconName, tip: SharedString| {
            div()
                .id(id)
                .p_2()
                .rounded(px(6.))
                .cursor_pointer()
                .text_color(light.opacity(0.85))
                .hover(|s| s.bg(light.opacity(0.12)).text_color(light))
                .child(Icon::new(icon).size(px(20.)))
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
        };

        let content: AnyElement = match (&viewer.image, &viewer.error) {
            (_, None) if viewer.pdf.as_ref().is_some_and(|(pages, _)| !pages.is_empty()) => {
                let (pages, total) = viewer.pdf.as_ref().expect("pages");
                let more = (*total as usize).saturating_sub(pages.len());
                v_flex()
                    .id("pdf-pages")
                    .size_full()
                    .overflow_y_scroll()
                    .items_center()
                    .gap_4()
                    .pb_6()
                    .children(pages.iter().enumerate().map(|(i, page)| {
                        // Format A4 supposé ; « contain » garde les proportions des autres formats.
                        div()
                            .id(SharedString::from(format!("pdf-page-{i}")))
                            .flex_none()
                            .w(px(820.))
                            .h(px(1160.))
                            .max_w_full()
                            .bg(white())
                            .shadow_lg()
                            .child(img(page.clone()).size_full().object_fit(ObjectFit::Contain))
                    }))
                    .when(more > 0, |el| {
                        el.child(
                            div()
                                .secondary_size()
                                .text_color(light.opacity(0.7))
                                .child(t!("viewer.pdf_more", count = more)),
                        )
                    })
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .into_any_element()
            }
            (_, Some(err)) => div().text_color(light.opacity(0.8)).child(err.clone()).into_any_element(),
            (Some(image), None) => div()
                .id("viewer-image")
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child({
                    // Pixels de l'image ramenés en pixels d'écran : jamais plus grande
                    // que nature ; réduite seulement si elle dépasse la fenêtre.
                    let (w, h) = (viewer.file.width as f32, viewer.file.height as f32);
                    let picture = img(image.clone())
                        .id("viewer-picture")
                        .object_fit(ObjectFit::Contain)
                        .max_w_full()
                        .max_h_full();
                    if w > 0. && h > 0. {
                        picture.w(px(w / self.scale)).h(px(h / self.scale))
                    } else {
                        picture.size_full()
                    }
                })
                // Un clic sur l'image ne ferme pas la visionneuse.
                .on_click(|_, _, cx| cx.stop_propagation())
                .context_menu(image_menu(&cx.entity(), &viewer.file))
                .into_any_element(),
            (None, None) => div().text_color(light.opacity(0.8)).child(t!("common.loading")).into_any_element(),
        };

        Some(
            div()
                .id("viewer")
                // Bloque la souris pour ce qui est dessous (survols, infobulles).
                .occlude()
                .track_focus(&self.viewer_focus)
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                // Opaque: through a translucent backdrop, GPUI's renderer lets
                // the rounded corners and shadows below come out white.
                .bg(self.palette.center_bg.blend(black().opacity(0.9)))
                .text_color(light)
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| match ev.keystroke.key.as_str() {
                    "escape" => this.close_viewer(cx),
                    "left" => this.viewer_step(-1, cx),
                    "right" => this.viewer_step(1, cx),
                    _ => {}
                }))
                .on_click(cx.listener(|this, _, _, cx| this.close_viewer(cx)))
                .child(
                    v_flex()
                        .size_full()
                        .child(
                            h_flex()
                                .h(px(60.))
                                .flex_none()
                                .px_5()
                                .gap_2()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .child(div().truncate().font_semibold().child(file.name.clone()))
                                        .child(
                                            div().caption_size().text_color(light.opacity(0.6)).child(match position {
                                                Some((ix, count)) => t!(
                                                    "viewer.position",
                                                    size = file.human_size(),
                                                    index = ix + 1,
                                                    count = count
                                                )
                                                .to_string(),
                                                None => file.human_size(),
                                            }),
                                        ),
                                )
                                .when(viewer.pdf.is_none() && viewer.file.is_image(), |el| {
                                    el.child(action("viewer-copy", IconName::Copy, t!("image.copy").into()).on_click(
                                        cx.listener({
                                            let file = file.clone();
                                            move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.copy_image(file.clone(), window, cx);
                                            }
                                        }),
                                    ))
                                })
                                .child(
                                    action("viewer-download", IconName::Download, t!("common.download").into())
                                        .on_click(cx.listener({
                                            let file = file.clone();
                                            move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.download(file.clone(), false, cx);
                                            }
                                        })),
                                )
                                .child(action("viewer-close", IconName::X, t!("viewer.close").into()).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.close_viewer(cx);
                                    }),
                                )),
                        )
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .p_6()
                                .when(position.is_some(), |el| el.px(px(76.)))
                                .child(content)
                                .children(
                                    position
                                        .map(|(ix, count)| {
                                            let arrow =
                                                |id: &'static str, icon: IconName, tip: SharedString, delta: isize| {
                                                    div()
                                                        .absolute()
                                                        .top_0()
                                                        .bottom_0()
                                                        .w(px(76.))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .child(
                                                            div()
                                                                .id(id)
                                                                .size(px(44.))
                                                                .rounded_full()
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .cursor_pointer()
                                                                .bg(light.opacity(0.08))
                                                                .text_color(light.opacity(0.85))
                                                                .hover(|s| s.bg(light.opacity(0.18)).text_color(light))
                                                                .child(Icon::new(icon).size(px(22.)))
                                                                .tooltip(move |window, cx| {
                                                                    gpui_kit::component::tooltip::Tooltip::new(
                                                                        tip.clone(),
                                                                    )
                                                                    .build(window, cx)
                                                                })
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    cx.stop_propagation();
                                                                    this.viewer_step(delta, cx);
                                                                })),
                                                        )
                                                };
                                            // Placed against the edges of this area: no
                                            // previous on the first, no next on the last.
                                            [
                                                (ix > 0).then(|| {
                                                    arrow(
                                                        "viewer-previous",
                                                        IconName::ChevronLeft,
                                                        t!("viewer.previous").into(),
                                                        -1,
                                                    )
                                                    .left_0()
                                                }),
                                                (ix + 1 < count).then(|| {
                                                    arrow(
                                                        "viewer-next",
                                                        IconName::ChevronRight,
                                                        t!("viewer.next").into(),
                                                        1,
                                                    )
                                                    .right_0()
                                                }),
                                            ]
                                        })
                                        .into_iter()
                                        .flatten()
                                        .flatten(),
                                ),
                        )
                        .when(position.is_some(), |el| el.child(self.render_viewer_strip(viewer, cx))),
                ),
        )
    }
}

impl Render for ChatApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_mcp_screen();
        self.sync_title_bar(window);
        if self.screen == Screen::Chat {
            self.sync_spelling(cx);
            self.sync_composers(window, cx);
        }
        // Glisser terminé ou sorti de la fenêtre : plus de zone de dépôt.
        if self.file_drag.is_some() && !cx.has_active_drag() {
            self.file_drag = None;
        }
        self.scale = window.scale_factor();
        DISPLAY_SCALE.store(self.scale.to_bits(), std::sync::atomic::Ordering::Relaxed);
        self.viewport_w = window.viewport_size().width / px(1.);
        self.viewport_h = window.viewport_size().height / px(1.);
        // Fenêtre fermée : son champ n'est plus affiché, le focus revient à
        // l'application (sinon les raccourcis ne répondent plus).
        let orphan = self.dialog.is_none()
            && (self.dialog_input.read(cx).focus_handle(cx).is_focused(window)
                || self.dialog_comment.read(cx).focus_handle(cx).is_focused(window));
        if self.screen == Screen::Chat && (window.focused(cx).is_none() || orphan) {
            window.focus(&self.root_focus, cx);
        }
        self.update_badge();
        self.apply_pending_text(window, cx);
        let content = match self.screen {
            Screen::Login | Screen::Connecting => self.render_login(cx).into_any_element(),
            Screen::Chat => self.render_chat(cx).into_any_element(),
        };
        // Text that is given no role of its own is set like what is read.
        let content = div().size_full().text_size(px(fonts::BODY)).child(content).into_any_element();
        // Some Wayland compositors (GNOME) draw no title bar for applications:
        // when the window ends up client-decorated, draw ours. The frame and
        // its resize edges already come from the kit's root view. On macOS the
        // native bar is transparent and ours, in the theme's colours, takes
        // its place (Windows colours its native bar: `sync_title_bar`).
        if super::draws_title_bar(window) {
            let title = div().secondary_size().child(crate::desktop::window_title());
            return v_flex()
                .size_full()
                .child(TitleBar::new().child(title))
                .child(div().flex_1().min_h_0().child(content))
                .into_any_element();
        }
        content
    }
}

// ----------------------------------------------------------------------
// Dates
// ----------------------------------------------------------------------

/// « 1 mention », « 3 mentions » (lecteur d'écran).
fn a11y_mentions(count: i64) -> String {
    if count == 1 { t!("a11y.mentions.one").to_string() } else { t!("a11y.mentions.other", count = count).to_string() }
}

fn local(ms: i64) -> Option<chrono::DateTime<chrono::Local>> {
    use chrono::TimeZone;
    chrono::Local.timestamp_millis_opt(ms).single()
}

fn day_of(ms: i64) -> Option<chrono::NaiveDate> {
    local(ms).map(|t| t.date_naive())
}

/// Calque sur la liste des messages : une molette vers le bas alors que la
/// liste suit déjà le dernier message n'a rien à faire défiler, on l'arrête
/// avant le rebond. Sinon, dans un long canal aux hauteurs encore estimées,
/// le rebond repositionne la liste un peu au-dessus du bas, elle cesse de
/// suivre et le bouton « Aller au présent » apparaît.
fn swallow_wheel_at_tail(
    scroller: Entity<gpui_kit::component::message_scroller::MessageScrollerState>,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let scroller = scroller.clone();
            window.on_mouse_event(move |ev: &ScrollEvent, phase, _, cx| {
                let down = match ev.delta {
                    ScrollDelta::Lines(d) => d.y < 0.,
                    ScrollDelta::Pixels(d) => d.y < px(0.),
                };
                if phase == DispatchPhase::Capture
                    && down
                    && bounds.contains(&ev.position)
                    && scroller.read(cx).is_following_tail()
                {
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .size_full()
}

/// Hauteur d'une ligne de la zone de saisie (texte et marges internes).
const COMPOSER_LINE: f32 = 36.;

/// « 14:32 ».
fn format_hour(ms: i64) -> String {
    local(ms).map(|t| t.format(settings::time_format()).to_string()).unwrap_or_default()
}

/// Heure dans l'en-tête d'un message (la date est donnée par le séparateur).
fn format_time(ms: i64) -> String {
    format_hour(ms)
}

/// « Aujourd'hui », « Hier », « jeudi 19 novembre » ou « 3 mars 2025 ».
fn day_label(ms: i64) -> String {
    day_label_with(ms, false)
}

/// Comme `day_label`, au fil d'une phrase (« hier », « today »).
fn day_label_inline(ms: i64) -> String {
    day_label_with(ms, true)
}

fn day_label_with(ms: i64, inline: bool) -> String {
    use chrono::Datelike;
    let Some(t) = local(ms) else { return String::new() };
    let today = chrono::Local::now().date_naive();
    let date = t.date_naive();
    let month = t!(MONTHS[date.month0() as usize]);
    if date == today {
        if inline { t!("dates.today_inline") } else { t!("dates.today") }.into()
    } else if Some(date) == today.pred_opt() {
        if inline { t!("dates.yesterday_inline") } else { t!("dates.yesterday") }.into()
    } else if date.year() == today.year() {
        let weekday = t!(WEEKDAYS[date.weekday().num_days_from_monday() as usize]);
        t!("dates.this_year", weekday = weekday, day = date.day(), month = month).into()
    } else {
        t!("dates.other_year", day = date.day(), month = month, year = date.year()).into()
    }
}

/// Clés des jours de la semaine (lundi d'abord) et des mois.
const WEEKDAYS: [&str; 7] = [
    "dates.weekdays.monday",
    "dates.weekdays.tuesday",
    "dates.weekdays.wednesday",
    "dates.weekdays.thursday",
    "dates.weekdays.friday",
    "dates.weekdays.saturday",
    "dates.weekdays.sunday",
];
const MONTHS: [&str; 12] = [
    "dates.months.january",
    "dates.months.february",
    "dates.months.march",
    "dates.months.april",
    "dates.months.may",
    "dates.months.june",
    "dates.months.july",
    "dates.months.august",
    "dates.months.september",
    "dates.months.october",
    "dates.months.november",
    "dates.months.december",
];

/// The day, as a heading above its messages.
fn date_separator(ms: i64, gutter: f32, p: &Palette) -> impl IntoElement {
    div()
        .w_full()
        .px(px(gutter))
        .pt(px(18.))
        .pb(px(4.))
        .title_size()
        .font_bold()
        .title_font()
        .text_color(p.center_color)
        .child(day_label(ms))
}

/// Taille d'affichage d'une image jointe : au plus 420 × 300, proportions gardées.
fn image_box(width: i64, height: i64) -> (f32, f32) {
    const MAX_W: f32 = 420.;
    const MAX_H: f32 = 300.;
    if width <= 0 || height <= 0 {
        return (320., 180.);
    }
    let (w, h) = (width as f32, height as f32);
    let scale = (MAX_W / w).min(MAX_H / h).min(1.0);
    ((w * scale).max(48.), (h * scale).max(48.))
}

/// Icône selon l'extension du fichier.
fn file_icon(extension: &str) -> &'static str {
    match extension.to_lowercase().as_str() {
        "pdf" => "📕",
        "doc" | "docx" | "odt" | "rtf" | "txt" | "md" => "📝",
        "xls" | "xlsx" | "ods" | "csv" => "📊",
        "ppt" | "pptx" | "odp" => "📽",
        "zip" | "gz" | "tar" | "7z" | "rar" => "🗜",
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" => "🖼",
        "mp3" | "wav" | "ogg" | "flac" => "🎵",
        "mp4" | "mov" | "avi" | "mkv" | "webm" => "🎬",
        "rs" | "js" | "ts" | "py" | "php" | "go" | "java" | "json" | "yml" | "yaml" | "sql" | "sh" => "💻",
        _ => "📎",
    }
}

/// Ligne « Nouveaux messages », dans la couleur prévue par le thème.
fn new_messages_separator(gutter: f32, p: &Palette) -> impl IntoElement {
    h_flex()
        .w_full()
        .px(px(gutter))
        .pt_3()
        .gap_3()
        .child(div().flex_1().h(px(1.)).bg(p.new_separator))
        .child(div().caption_size().font_semibold().text_color(p.new_separator).child(t!("messages.new_messages")))
        .child(div().flex_1().h(px(1.)).bg(p.new_separator))
}

/// Resolves the images of the Markdown: `mm-twemoji:` and `mm-emoji:name` to
/// emojis, any other address to the picture loaded for it. Nothing is fetched
/// from here: an address not loaded (yet) is a transparent image.
pub(super) fn image_resolver(
    emojis: Arc<HashMap<String, Arc<Image>>>,
    pictures: Arc<HashMap<String, Arc<Image>>>,
) -> impl Fn(&SharedUri) -> ImageSource + Send + Sync + 'static {
    move |uri: &SharedUri| {
        if let Some(address) = uri.strip_prefix(emoji::TWEMOJI_SCHEME) {
            let (hex, size) = emoji_address(address);
            let image = twemoji_image(&emoji::from_hex(hex), size);
            return ImageSource::Image(image.unwrap_or_else(transparent_pixel));
        }
        match uri.strip_prefix(markdown::CUSTOM_EMOJI_SCHEME) {
            Some(name) => match emojis.get(name) {
                Some(image) => ImageSource::Image(image.clone()),
                // Pas encore chargé : image transparente, remplacée au prochain rendu.
                None => ImageSource::Image(transparent_pixel()),
            },
            None => ImageSource::Image(pictures.get(uri.as_ref()).cloned().unwrap_or_else(transparent_pixel)),
        }
    }
}

/// Code points and size of a Twemoji address (`1f600@20`). The address may
/// come from the text of a message: its size is kept within what the app
/// itself asks for, so that nobody can have a huge bitmap made.
fn emoji_address(address: &str) -> (&str, f32) {
    let (hex, size) = address.split_once('@').unwrap_or((address, ""));
    let size = size.parse::<f32>().ok().filter(|size| size.is_finite()).unwrap_or(20.);
    (hex, size.clamp(8., 64.))
}

/// Display scale of the window, kept for the images drawn at their exact size.
static DISPLAY_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn display_scale() -> f32 {
    match f32::from_bits(DISPLAY_SCALE.load(std::sync::atomic::Ordering::Relaxed)) {
        scale if scale > 0. => scale,
        _ => 1.,
    }
}

/// Twemoji image of an emoji (an SVG embedded in the application), made for
/// `size` logical pixels and kept in memory.
///
/// GPUI turns an SVG image into a bitmap at a fixed multiple of the drawing's
/// own size, whatever size it is then shown at, and the screen shrinks that
/// bitmap with a single sample per pixel: from 72 px down to 24, curves came
/// out jagged, which a dark background made obvious. The drawing is given
/// the size that makes the bitmap land on the screen's own pixels.
fn twemoji_image(glyph: &str, size: f32) -> Option<Arc<Image>> {
    /// By emoji and by width in screen pixels.
    type Cache = std::sync::Mutex<HashMap<(String, u32), Arc<Image>>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    // Bounded whatever the caller asks: the bitmap and the cache stay small.
    let device = ((size * display_scale()).round() as u32).clamp(1, 256);
    let key = (glyph.to_string(), device);
    let cache = CACHE.get_or_init(Default::default);
    if let Some(image) = cache.lock().ok()?.get(&key) {
        return Some(image.clone());
    }
    let image =
        Arc::new(Image::from_bytes(ImageFormat::Svg, sized_svg(emoji::twemoji_svg(glyph)?, device).into_bytes()));
    cache.lock().ok()?.insert(key, image.clone());
    Some(image)
}

/// The drawing, told its own size so that GPUI's bitmap of it is `device`
/// pixels wide.
fn sized_svg(svg: &str, device: u32) -> String {
    let side = device as f32 / SMOOTH_SVG_SCALE_FACTOR;
    svg.replacen("<svg ", &format!(r#"<svg width="{side}" height="{side}" "#), 1)
}

/// Emoji dessiné en Twemoji, sinon avec la police du système.
fn emoji_face(glyph: &str, size: f32) -> AnyElement {
    match twemoji_image(glyph, size) {
        Some(image) => img(image).size(px(size)).flex_none().into_any_element(),
        None => div().text_size(px(size * 0.9)).child(glyph.to_string()).into_any_element(),
    }
}

fn transparent_pixel() -> Arc<Image> {
    static PIXEL: OnceLock<Arc<Image>> = OnceLock::new();
    PIXEL
        .get_or_init(|| {
            let mut png = Vec::new();
            let _ = image::RgbaImage::new(1, 1).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png);
            Arc::new(Image::from_bytes(ImageFormat::Png, png))
        })
        .clone()
}

/// Heure dans le fuseau `tz` (« 14:32 ») et écart avec l'heure locale.
fn local_time(tz: &str) -> Option<(String, String)> {
    use chrono::Offset as _;
    let tz: chrono_tz::Tz = tz.parse().ok()?;
    let there = chrono::Utc::now().with_timezone(&tz);
    let theirs = there.offset().fix().local_minus_utc();
    let mine = chrono::Local::now().offset().local_minus_utc();
    Some((there.format(settings::time_format()).to_string(), offset_label((theirs - mine) / 60)))
}

fn offset_label(minutes: i32) -> String {
    if minutes == 0 {
        return t!("time.same_as_you").into();
    }
    let (h, m) = (minutes.abs() / 60, minutes.abs() % 60);
    let span = if m == 0 { t!("time.hours", h = h) } else { t!("time.hours_minutes", h = h, m = format!("{m:02}")) };
    if minutes > 0 { t!("time.ahead", span = span) } else { t!("time.behind", span = span) }.into()
}

#[cfg(test)]
mod profile_tests {
    use super::offset_label;

    #[test]
    fn decalage_horaire_lisible() {
        assert_eq!(offset_label(0), t!("time.same_as_you"));
        assert_eq!(offset_label(-360), t!("time.behind", span = t!("time.hours", h = 6)));
        assert_eq!(offset_label(330), t!("time.ahead", span = t!("time.hours_minutes", h = 5, m = "30")));
        // Avec le catalogue français, le texte d'origine.
        let fr = |span| t!("time.ahead", locale = "fr", span = span);
        assert_eq!(fr(t!("time.hours_minutes", locale = "fr", h = 5, m = "30")), "5 h 30 d'avance");
    }
}

/// Action d'une proposition de recherche.
enum SearchPick {
    /// Insère un filtre dans le champ (la saisie continue).
    Insert(String),
    /// Lance la recherche telle quelle.
    Run(String),
}

/// Lien trouvé dans un message du canal.
pub(crate) struct ChannelLink {
    pub(crate) title: Option<String>,
    pub(crate) url: String,
    pub(crate) user_id: String,
    pub(crate) at: i64,
}

/// Adresses web d'un texte (ponctuation finale retirée).
fn extract_urls(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for start in ["https://", "http://"] {
        let mut rest = text;
        while let Some(i) = rest.find(start) {
            let tail = &rest[i..];
            let end = tail
                .find(|c: char| c.is_whitespace() || matches!(c, ')' | '>' | '"' | '\'' | ']' | '<'))
                .unwrap_or(tail.len());
            let url = tail[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
            if url.len() > start.len() && !out.iter().any(|u| u == url) {
                out.push(url.to_string());
            }
            rest = &tail[end.max(1)..];
        }
    }
    out
}

/// Mention ou étiquette reconnue dans un message.
struct TagData {
    hashtag: bool,
    value: String,
}

/// Text of the primary selection: what was last selected with the mouse, in
/// any application. Linux only.
#[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
fn primary_text(cx: &App) -> Option<String> {
    #[cfg(target_os = "linux")]
    return cx.read_from_primary().and_then(|item| item.text()).filter(|text| !text.is_empty());
    #[cfg(not(target_os = "linux"))]
    None
}

type DiffHighlighter = dyn Fn(&CodeBlock) -> Vec<(Range<usize>, HighlightStyle)> + Send + Sync;

/// The highlighter of diff blocks, one per colour mode: a code block keeps
/// its highlights only while it is handed the same `Arc`.
fn diff_highlighter(dark: bool) -> Arc<DiffHighlighter> {
    static SHARED: [OnceLock<Arc<DiffHighlighter>>; 2] = [OnceLock::new(), OnceLock::new()];
    SHARED[usize::from(dark)]
        .get_or_init(|| {
            let text = |hex: u32| HighlightStyle { color: Some(rgb(hex).into()), ..Default::default() };
            let line = |hex: u32, tint: u32, opacity: f32| HighlightStyle {
                color: Some(rgb(hex).into()),
                background_color: Some(Hsla::from(rgb(tint)).opacity(opacity)),
                ..Default::default()
            };
            let (added, removed, hunk, header) = if dark {
                (line(0xaff5b4, 0x2ea043, 0.25), line(0xffdcd7, 0xf85149, 0.22), text(0xd2a8ff), text(0x8b949e))
            } else {
                (line(0x116329, 0x2da44e, 0.15), line(0x82071e, 0xcf222e, 0.12), text(0x8250df), text(0x57606a))
            };
            Arc::new(move |block: &CodeBlock| {
                let code = block.code();
                // Runs without gaps, as the kit's own highlighter returns them.
                let mut runs = Vec::new();
                let mut cursor = 0;
                for (range, kind) in markdown::diff_lines(&code) {
                    if range.is_empty() {
                        continue;
                    }
                    if cursor < range.start {
                        runs.push((cursor..range.start, HighlightStyle::default()));
                    }
                    cursor = range.end;
                    let style = match kind {
                        markdown::DiffLine::Added => added,
                        markdown::DiffLine::Removed => removed,
                        markdown::DiffLine::Hunk => hunk,
                        markdown::DiffLine::Header => header,
                    };
                    runs.push((range, style));
                }
                if cursor < code.len() {
                    runs.push((cursor..code.len(), HighlightStyle::default()));
                }
                runs
            })
        })
        .clone()
}

/// The fenced source of a diff block, as its nested view parses it.
struct DiffSource(SharedString);

/// Fenced `diff` and `patch` blocks. The kit's highlighter knows the language
/// but has no colour for added and removed lines, and it cannot be replaced
/// for one language only, so these blocks are drawn by a nested view that has
/// a highlighter of its own.
struct DiffPlugin {
    dark: bool,
}

impl MarkdownPlugin for DiffPlugin {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "mm-diff"
    }

    fn parse(&self, node: &markdown_ast::Node, _cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let markdown_ast::Node::Code(code) = node else { return None };
        if !markdown::is_diff(code.lang.as_deref()?) {
            return None;
        }
        // A fence longer than any run of backticks in the code.
        let longest = code.value.split(|c| c != '`').map(str::len).max().unwrap_or(0);
        let fence = "`".repeat(longest.max(2) + 1);
        let source = format!("{fence}diff\n{}\n{fence}", code.value);
        Some(MarkdownNode::new("mm-diff", DiffSource(source.clone().into())).text(code.value.clone()).markdown(source))
    }

    fn render(&self, node: &MarkdownNode, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let Some(DiffSource(source)) = node.data::<DiffSource>() else {
            return div().child(node.as_text().to_string()).into_any_element();
        };
        let start = node.source_range().map(|range| range.start).unwrap_or_default();
        gpui_kit::base::TextView::markdown(SharedString::from(format!("diff-{start}")), source.clone())
            .shared_code_block_highlighter(diff_highlighter(self.dark))
            .into_any_element()
    }
}

/// Affiche `@nom` et `#étiquette` en pastilles cliquables : carte de profil
/// pour une personne, recherche pour une étiquette. Vos propres mentions (et
/// @here, @channel, @all) sont surlignées.
/// Mot-clé surligné (paramètres de notification).
struct KeywordData;

struct TagPlugin {
    me: String,
    /// Mots-clés surlignés (une mention `@clé` l'est aussi).
    keywords: Vec<String>,
    palette: Palette,
    app: WeakEntity<ChatApp>,
}

impl MarkdownPlugin for TagPlugin {
    fn name(&self) -> &str {
        "mm-tag"
    }

    fn parse(&self, node: &markdown_ast::Node, _cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let markdown_ast::Node::Link(link) = node else { return None };
        if let Some(hex) = link.url.strip_prefix(markdown::KEYWORD_SCHEME) {
            let text = markdown::keyword_text(hex)?;
            return Some(MarkdownNode::new("mm-tag", KeywordData).text(text));
        }
        let (hashtag, value) = match link.url.strip_prefix(markdown::MENTION_SCHEME) {
            Some(v) => (false, v),
            None => (true, link.url.strip_prefix(markdown::HASHTAG_SCHEME)?),
        };
        let text = format!("{}{value}", if hashtag { '#' } else { '@' });
        Some(MarkdownNode::new("mm-tag", TagData { hashtag, value: value.to_string() }).text(text))
    }

    fn render(&self, node: &MarkdownNode, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let p = self.palette;
        if node.data::<KeywordData>().is_some() {
            // Mot-clé surligné : simple fond, rien à cliquer.
            return div()
                .px(px(2.))
                .rounded(px(3.))
                .bg(p.mention_highlight_bg.opacity(0.6))
                .text_color(p.center_color)
                .child(node.as_text().to_string())
                .into_any_element();
        }
        let Some(tag) = node.data::<TagData>() else {
            return div().child(node.as_text().to_string()).into_any_element();
        };
        let mine = !tag.hashtag
            && (tag.value.eq_ignore_ascii_case(&self.me)
                || matches!(tag.value.as_str(), "here" | "channel" | "all")
                || self.keywords.iter().any(|k| k.strip_prefix('@') == Some(tag.value.to_lowercase().as_str())));
        let (bg, fg) = match (tag.hashtag, mine) {
            (true, _) => (transparent_black(), p.link),
            (false, true) => (p.mention_highlight_bg.opacity(0.6), p.center_color),
            (false, false) => (p.link.opacity(0.13), p.link),
        };
        let (app, value, hashtag) = (self.app.clone(), tag.value.clone(), tag.hashtag);
        let start = node.source_range().map(|r| r.start).unwrap_or_default();
        div()
            .id(SharedString::from(format!("tag-{start}-{value}")))
            .px(px(if tag.hashtag { 0. } else { 3. }))
            .rounded(px(4.))
            .bg(bg)
            .text_color(fg)
            .font_semibold()
            .cursor_pointer()
            .hover(|s| s.underline())
            .child(node.as_text().to_string())
            .on_click(move |ev, window, cx| {
                // The click is for the tag, not for the message around it.
                cx.stop_propagation();
                let (value, at) = (value.clone(), ev.position());
                let _ = app.update(cx, |this, cx| {
                    if hashtag {
                        this.search_for(format!("#{value}"), window, cx);
                    } else {
                        this.open_profile_by_name(value, at, window, cx);
                    }
                });
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod link_tests {
    use super::extract_urls;

    #[test]
    fn adresses_dans_le_texte() {
        let urls = extract_urls("Voir https://ex.org/a. et [doc](https://doc.ex.org/x?y=1), http://b.fr!");
        assert_eq!(urls, vec!["https://ex.org/a", "https://doc.ex.org/x?y=1", "http://b.fr"]);
    }
}

/// Largeur utile de la galerie des médias (panneau moins ses marges).
const MEDIA_ROW_WIDTH: f32 = THREAD_WIDTH - 2. * 12. - 2.;
/// Hauteur visée d'une ligne de la galerie.
const MEDIA_ROW_HEIGHT: f32 = 120.;

/// Proportions d'un média (largeur / hauteur), bornées pour les formats extrêmes.
fn media_ratio(f: &FileInfo) -> f32 {
    if f.width > 0 && f.height > 0 {
        (f.width as f32 / f.height as f32).clamp(0.5, 3.0)
    } else if f.is_video() {
        16. / 9.
    } else {
        1.
    }
}

/// Répartit les médias en lignes qui remplissent `width` en gardant les
/// proportions : chaque ligne est mise à l'échelle pour tomber juste. La
/// dernière ligne, incomplète, garde la hauteur visée.
fn justify_rows(files: &[FileInfo], width: f32, target: f32, gap: f32) -> Vec<Vec<(FileInfo, f32, f32)>> {
    let mut rows = Vec::new();
    let mut row: Vec<(FileInfo, f32)> = Vec::new();
    let mut sum = 0.;
    let height = |n: usize, sum: f32| (width - gap * (n - 1) as f32) / sum;
    for f in files {
        let r = media_ratio(f);
        row.push((f.clone(), r));
        sum += r;
        let h = height(row.len(), sum);
        if h <= target {
            // Coupe avant ou après cette image : la hauteur la plus proche de la visée.
            let before = (row.len() > 1).then(|| height(row.len() - 1, sum - r));
            match before {
                Some(hb) if (hb - target).abs() < (target - h) => {
                    let last = row.pop().expect("ligne non vide");
                    rows.push(row.drain(..).map(|(f, r)| (f, (r * hb).floor(), hb.floor())).collect());
                    sum = last.1;
                    row.push(last);
                }
                _ => {
                    rows.push(row.drain(..).map(|(f, r)| (f, (r * h).floor(), h.floor())).collect());
                    sum = 0.;
                }
            }
        }
    }
    if !row.is_empty() {
        rows.push(row.into_iter().map(|(f, r)| (f, (r * target).floor(), target)).collect());
    }
    rows
}

/// « Novembre 2026 ».
fn month_label(ms: i64) -> String {
    use chrono::Datelike as _;
    let Some(date) = chrono::DateTime::from_timestamp_millis(ms) else { return String::new() };
    let date = date.with_timezone(&chrono::Local);
    let month = t!(MONTHS[date.month0() as usize]);
    t!("dates.month_year", month = capitalize(&month), year = date.year()).into()
}

/// Première lettre en majuscule (« novembre » → « Novembre »).
fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Titre affiché d'un groupe de la liste des membres.
fn member_group_title(group: &str) -> SharedString {
    match group {
        "admins" => t!("members.groups.admins"),
        "online" => t!("status.online"),
        "away" => t!("status.away"),
        "dnd" => t!("status.dnd"),
        _ => t!("status.offline"),
    }
    .into()
}

/// Couleur d'un groupe de la liste des membres.
fn group_color(group: &str, p: &Palette) -> Hsla {
    match group {
        "admins" => p.button_bg,
        "online" => p.online,
        "away" => p.away,
        "dnd" => p.dnd,
        _ => p.center_color.opacity(0.5),
    }
}

/// Même teinte, décalée (`dh`) et plus claire ou plus foncée (`dl`).
fn shade(c: Hsla, dh: f32, dl: f32) -> Hsla {
    hsla((c.h + dh).rem_euclid(1.), c.s, (c.l + dl).clamp(0., 1.), c.a)
}

/// Couleur stable d'un canal, tirée de son nom, parmi des teintes lisibles
/// avec du texte blanc.
fn badge_color(name: &str) -> Hsla {
    const HUES: [f32; 12] = [0.98, 0.04, 0.09, 0.30, 0.40, 0.48, 0.54, 0.60, 0.67, 0.74, 0.82, 0.90];
    let mut hash: u32 = 0x811c9dc5;
    for b in name.bytes() {
        hash = (hash ^ b as u32).wrapping_mul(0x01000193);
    }
    let hue = HUES[(hash % HUES.len() as u32) as usize];
    // Jaunes et verts plus sombres pour garder le texte blanc lisible.
    let l = if (0.08..0.45).contains(&hue) { 0.40 } else { 0.50 };
    hsla(hue, 0.58, l, 1.)
}

/// The colours of a channel's badge on a surface: a light tint of the channel's
/// hue, and the ink of the symbol drawn on it, light on a dark surface and
/// dark on a light one.
fn badge_colors(name: &str, surface: Hsla) -> (Hsla, Hsla) {
    let hue = badge_color(name).h;
    if surface.l < 0.5 {
        (hsla(hue, 0.60, 0.62, 0.22), hsla(hue, 0.72, 0.80, 1.))
    } else {
        (hsla(hue, 0.60, 0.48, 0.15), hsla(hue, 0.65, 0.34, 1.))
    }
}

#[cfg(test)]
mod badge_tests {
    use super::{FileInfo, badge_color, badge_colors, justify_rows};
    use gpui_kit::hsla;

    #[test]
    fn an_emoji_size_from_a_message_is_bounded() {
        assert_eq!(super::emoji_address("1f600@20"), ("1f600", 20.));
        assert_eq!(super::emoji_address("1f600-fe0f@34"), ("1f600-fe0f", 34.));
        assert_eq!(super::emoji_address("1f600"), ("1f600", 20.));
        assert_eq!(super::emoji_address("1f600@99999999"), ("1f600", 64.));
        assert_eq!(super::emoji_address("1f600@-5"), ("1f600", 8.));
        for odd in ["1f600@nan", "1f600@inf", "1f600@", "1f600@big"] {
            assert_eq!(super::emoji_address(odd), ("1f600", 20.), "{odd}");
        }
    }

    #[test]
    fn an_emoji_drawing_is_sized_for_the_screen() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 36 36"><circle r="18"/></svg>"#;
        // GPUI doubles the drawing's size: half of 24 gives a 24 px bitmap.
        let sized = super::sized_svg(svg, 24);
        assert!(sized.starts_with(r#"<svg width="12" height="12" xmlns"#), "{sized}");
        assert!(sized.ends_with(r#"viewBox="0 0 36 36"><circle r="18"/></svg>"#));
        assert!(super::sized_svg(svg, 25).contains(r#"width="12.5""#));
    }

    #[test]
    fn a_server_is_named_by_its_host() {
        assert_eq!(super::server_host("https://chat.example.com/"), "chat.example.com");
        assert_eq!(super::server_host("http://localhost:8065"), "localhost:8065");
        assert_eq!(super::server_host("www.example.com"), "example.com");
    }

    #[test]
    fn badge_symbol_stands_out_on_dark_and_light_surfaces() {
        let (dark, light) = (hsla(0.6, 0.5, 0.2, 1.), hsla(0., 0., 1., 1.));
        let ((tint_d, ink_d), (tint_l, ink_l)) =
            (badge_colors("town-square", dark), badge_colors("town-square", light));
        assert!(ink_d.l > 0.7 && ink_l.l < 0.4);
        // A tint, not a fill: the surface shows through.
        assert!(tint_d.a < 0.3 && tint_l.a < 0.3);
        assert_eq!(ink_d.h, badge_color("town-square").h);
    }

    #[test]
    fn couleur_stable() {
        assert_eq!(badge_color("town-square"), badge_color("town-square"));
    }

    #[test]
    fn galerie_justifiee() {
        let f = |w, h| FileInfo { width: w, height: h, ..Default::default() };
        let files = vec![f(1600, 900), f(800, 800), f(900, 1600), f(1200, 800), f(1000, 1000)];
        let rows = justify_rows(&files, 400., 120., 6.);
        // Chaque ligne complète remplit la largeur (à l'arrondi près).
        for row in &rows[..rows.len() - 1] {
            let total: f32 = row.iter().map(|(_, w, _)| w).sum::<f32>() + 6. * (row.len() - 1) as f32;
            assert!((total - 400.).abs() <= row.len() as f32, "{total}");
            assert!(row.iter().all(|(_, _, h)| *h <= 180.));
        }
        assert_eq!(rows.iter().map(Vec::len).sum::<usize>(), 5);
    }
}

/// Hauteur d'un message de bot réduit.
const BOT_MAX_HEIGHT: f32 = 92.;
/// Height of a notification line, inside its one-pixel border.
const BOT_LINE: f32 = 30.;

/// Estimation du nombre de lignes d'un message (texte et pièces jointes des
/// intégrations), pour savoir s'il vaut la peine de le réduire.
fn bot_post_lines(post: &Post) -> usize {
    let text_lines = |t: &str| t.lines().map(|l| 1 + l.chars().count() / 90).sum::<usize>();
    let mut lines = text_lines(&post.message);
    if let Some(list) = post.props.get("attachments").and_then(|a| a.as_array()) {
        for a in list {
            let field = |k: &str| a.get(k).and_then(|v| v.as_str()).unwrap_or_default();
            lines += 1 + text_lines(field("pretext")) + text_lines(field("text"));
            lines += a.get("fields").and_then(|f| f.as_array()).map_or(0, |f| f.len().div_ceil(2));
            if !field("image_url").is_empty() {
                lines += 6;
            }
        }
    }
    lines + post.metadata.files.len() * 3
}

/// Ouvre un lien d'un message : seulement le web et le courriel. Jamais
/// `file:`, un chemin local ou un protocole qui lancerait un programme.
/// Clic droit (et non gauche ou du milieu) sur un lien.
fn is_right_click(ev: &ClickEvent) -> bool {
    matches!(ev, ClickEvent::Mouse(click) if click.up.button == MouseButton::Right)
}

/// Clic sur un lien web : le bouton gauche ou du milieu l'ouvre, le droit
/// propose de le copier.
fn external_link_click(
    entity: Entity<ChatApp>,
) -> impl Fn(&SharedString, &ClickEvent, &mut Window, &mut App) + Send + Sync + 'static {
    move |url, ev, window, cx| {
        if is_right_click(ev) {
            cx.stop_propagation();
            let (url, at) = (url.to_string(), window.mouse_position());
            entity.update(cx, |this, cx| this.open_link_menu(url, at, window, cx));
        } else {
            open_link(url, cx);
        }
    }
}

fn open_link(url: &str, cx: &mut App) {
    cx.stop_propagation();
    if is_safe_link(url) {
        cx.open_url(url);
    }
}

fn is_safe_link(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    ["https://", "http://", "mailto:"].iter().any(|p| lower.starts_with(p))
}

#[cfg(test)]
mod link_safety_tests {
    use super::is_safe_link;

    #[test]
    fn seuls_web_et_courriel() {
        assert!(is_safe_link("https://github.com/x"));
        assert!(is_safe_link("HTTP://exemple.org"));
        assert!(is_safe_link("mailto:a@b.fr"));
        assert!(!is_safe_link("file:///C:/Windows/System32/calc.exe"));
        assert!(!is_safe_link("C:\\Windows\\notepad.exe"));
        assert!(!is_safe_link("ms-settings:"));
        assert!(!is_safe_link("javascript:alert(1)"));
    }
}

/// Critère d'appartenance à un groupe de la liste des membres.
type MemberFilter<'a> = Box<dyn Fn(&String) -> bool + 'a>;

/// Résumé d'une notification de bot sur une ligne : chapeau et titre de la
/// pièce jointe (sinon son texte, sinon le message), et sa couleur.
fn bot_summary(post: &Post) -> (String, Option<String>) {
    // Markdown d'une ligne : sans titre « ### », citation « > » ni puce, liens gardés.
    let clean = |l: &str| {
        // Titre Markdown (« ## Titre ») ou citation : marqueur retiré ; « #18342 » reste.
        let mut l = l.trim();
        let hashes = l.len() - l.trim_start_matches('#').len();
        if hashes > 0 && l[hashes..].starts_with(' ') {
            l = l[hashes..].trim_start();
        }
        let l = l.trim_start_matches('>').trim();
        let l = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")).unwrap_or(l);
        l.trim().to_string()
    };
    let first_line = |t: &str| t.lines().map(clean).find(|l| !l.is_empty()).unwrap_or_default();
    if let Some(a) = rich::attachments(post).into_iter().next() {
        let title = first_line(&a.title);
        let title =
            if title.is_empty() || a.title_link.is_empty() { title } else { format!("[{title}]({})", a.title_link) };
        let parts: Vec<String> = [first_line(&a.pretext), title].into_iter().filter(|s| !s.is_empty()).collect();
        let summary = if parts.is_empty() {
            // Last, for an attachment made of fields alone: its author, or the
            // first of its fields.
            let field = a.fields.first().map(|f| format!("{} {}", f.title.trim(), first_line(&f.value)));
            [
                first_line(&a.text),
                first_line(&a.fallback),
                first_line(&post.message),
                first_line(&a.author_name),
                first_line(field.as_deref().unwrap_or_default()),
            ]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or_default()
        } else {
            parts.join(" — ")
        };
        let color = (!a.color.is_empty()).then(|| a.color.clone());
        return (summary, color);
    }
    // Message Markdown (plugin GitHub) : les deux premières lignes, réunies.
    let lines: Vec<String> = post.message.lines().map(clean).filter(|l| !l.is_empty()).take(2).collect();
    (lines.join(" — "), None)
}

/// What a desktop notification says of a message: its text, or for a message
/// made of an attachment alone (most webhooks), the line that sums it up.
pub(super) fn notification_body(post: &Post) -> String {
    let text = crate::markdown::plain_text(&post.message);
    if !text.trim().is_empty() {
        return text;
    }
    crate::markdown::plain_text(&bot_summary(post).0)
}

#[cfg(test)]
mod bot_tests {
    use super::{bot_summary, notification_body};
    use crate::api::Post;

    #[test]
    fn a_notification_sums_up_a_webhook_that_has_no_text() {
        let alert = Post {
            props: serde_json::json!({ "from_webhook": "true", "attachments": [{
                "pretext": "**Alert** fired", "title": "Disk almost full", "title_link": "https://gitlab.example/alerts/7"
            }] }),
            ..Default::default()
        };
        assert_eq!(notification_body(&alert), "Alert fired — Disk almost full");
        let written = Post { message: "Deploying **now**".into(), props: alert.props.clone(), ..Default::default() };
        assert_eq!(notification_body(&written), "Deploying now");
    }

    #[test]
    fn plugin_github_reconnu_et_resume() {
        let post = Post {
            message: "#### Corriger l'export\n##### [glpi/glpi#12](https://x) nouvelle pull request\n\nCorps".into(),
            kind: "custom_git_pr".into(),
            props: serde_json::json!({ "from_plugin": true }),
            ..Default::default()
        };
        assert!(post.is_bot_post());
        let (summary, _) = bot_summary(&post);
        assert!(summary.starts_with("Corriger l'export — "), "{summary}");
        assert!(summary.contains("glpi/glpi#12"), "{summary}");
        // Un message ordinaire n'est pas un bot.
        assert!(!Post { message: "salut".into(), ..Default::default() }.is_bot_post());
    }

    /// A webhook notification as the server returns it: no message, and an
    /// attachment whose fields it wrote as `null`. It used to come out blank.
    #[test]
    fn a_webhook_attachment_without_fields_has_a_summary() {
        let post = Post {
            props: serde_json::json!({ "from_webhook": "true", "attachments": [{
                "id": 0, "fallback": "", "color": "#2f9e44", "pretext": "", "author_name": "",
                "title": "Ticket #1234", "title_link": "https://x/1234", "text": "A new ticket",
                "fields": null, "image_url": "", "thumb_url": "", "footer": "", "ts": null
            }] }),
            ..Default::default()
        };
        let (summary, colour) = bot_summary(&post);
        assert_eq!(summary, "[Ticket #1234](https://x/1234)");
        assert_eq!(colour.as_deref(), Some("#2f9e44"));
        // Made of fields alone: the first of them stands for it.
        let fields = Post {
            props: serde_json::json!({ "attachments": [{ "fields": [{ "title": "Status", "value": "Solved" }] }] }),
            ..Default::default()
        };
        assert_eq!(bot_summary(&fields).0, "Status Solved");
    }
}

/// Right-click menu of an attached image: copy it, or save it.
fn image_menu(
    entity: &Entity<ChatApp>,
    file: &FileInfo,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let (entity, file) = (entity.clone(), file.clone());
    move |menu, _, _| {
        let (copy, save) = ((entity.clone(), file.clone()), (entity.clone(), file.clone()));
        menu.item(PopupMenuItem::new(t!("image.copy")).icon(Icon::new(IconName::Copy)).on_click(
            move |_, window, cx| {
                let file = copy.1.clone();
                copy.0.update(cx, |this, cx| this.copy_image(file, window, cx))
            },
        ))
        .item(PopupMenuItem::new(t!("image.save")).icon(Icon::new(IconName::Download)).on_click(
            move |_, _, cx| {
                let file = save.1.clone();
                save.0.update(cx, |this, cx| this.download(file, false, cx))
            },
        ))
    }
}

/// A server as the user knows it: its host, without scheme or trailing slash.
/// A plus that adds something (a team, a channel, a member, a bookmark…).
/// They all look the same: faint, half the size of their button, with no tile
/// behind them until hovered. `size` is that of the button.
pub(crate) fn plus_button(id: impl Into<ElementId>, colour: Hsla, size: f32) -> Button {
    Button::new(id)
        .icon(Icon::new(IconName::Plus).size(px(size / 2.)).text_color(colour.opacity(0.5)))
        .rounded(px(size * 0.3))
        .with_size(px(size))
        .ghost()
}

fn server_host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.trim_start_matches("www.").trim_end_matches('/').to_string()
}

/// Background of the selected row of the sidebar.
fn sidebar_selected(p: &Palette) -> Hsla {
    p.sidebar_text.opacity(0.13)
}

/// Couleur d'une notification de bot sans pièce jointe (plugin GitHub),
/// d'après son contenu, comme les pastilles de GitHub.
fn notification_color(message: &str) -> Option<Hsla> {
    // Seulement le texte de l'événement : sans les lignes de titre (« #### … »)
    // ni le texte des liens (titres de PR ou de ticket, qui peuvent contenir
    // « fusionné », « fermé »…).
    let link = regex_lite_links();
    let m: String = message
        .lines()
        .filter(|l| {
            let hashes = l.trim_start().chars().take_while(|c| *c == '#').count();
            !(1..=4).contains(&hashes)
        })
        .map(|l| link.replace_all(l, " ").to_string())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| m.contains(w));
    let hex = if has(&["merged", "fusionn"]) {
        "#8250df"
    } else if has(&["requested changes", "changes requested", "modifications demand"]) {
        "#bc4c00"
    } else if has(&["closed", "fermé", "fermée"]) {
        "#cf222e"
    } else if has(&[
        "approved",
        "approuv",
        "new pull request",
        "opened",
        "reopened",
        "new issue",
        "nouvelle pull request",
        "nouveau ticket",
        "ouvert",
    ]) {
        "#1a7f37"
    } else if has(&["comment", "review", "revue"]) {
        "#0969da"
    } else if has(&["pushed", "push", "commit"]) {
        "#57606a"
    } else if has(&["release", "deploy", "déploi"]) {
        "#0e8a16"
    } else {
        return None;
    };
    crate::theme::parse_color(hex)
}

/// `[texte](adresse)` : un lien Markdown entier.
fn regex_lite_links() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\[[^\]]*\]\([^)]*\)").expect("motif valide"))
}

#[cfg(test)]
mod notification_color_tests {
    use super::notification_color;

    #[test]
    fn couleurs_github() {
        let c = |t: &str| notification_color(t).map(|h| (h.h * 360.).round() as i32);
        assert!(c("[glpi] Pull request #12 merged by lea").is_some());
        assert_ne!(c("Pull request merged"), c("Pull request closed"));
        assert_eq!(c("New pull request #3 opened"), c("Review approved"));
        assert_eq!(c("salut à tous"), None);
        // Le titre de la PR ne compte pas : nouvelle PR (vert), pas fusionnée (violet).
        let pr = "#### Corriger les tickets fusionnés
##### [glpi#12](https://x) nouvelle pull request de [lea](https://y)";
        assert_eq!(c(pr), c("New pull request"));
        let comment =
            "[glpi] Nouveau commentaire de [lea](https://y) sur [#12 Corriger les tickets fusionnés](https://x) :";
        assert_eq!(c(comment), c("commented"));
    }
}

/// La notification a-t-elle plus à montrer que son résumé d'une ligne ?
/// `fits` : nombre de caractères qui tiennent sur la ligne (selon la largeur).
fn bot_expandable(post: &Post, summary: &str, fits: usize) -> bool {
    let long_summary = markdown::plain_text(summary).chars().count() > fits;
    if let Some(a) = rich::attachments(post).into_iter().next() {
        let more =
            !a.text.trim().is_empty() || !a.fields.is_empty() || !a.image_url.is_empty() || !a.actions.is_empty();
        return more || long_summary || rich::attachments(post).len() > 1;
    }
    let lines = post.message.lines().filter(|l| !l.trim().is_empty()).count();
    lines > 2 || long_summary || !post.metadata.files.is_empty()
}

#[cfg(test)]
mod expand_tests {
    use super::{bot_expandable, bot_summary};
    use crate::api::Post;

    #[test]
    fn une_ligne_sans_repli() {
        let short = Post { message: "[glpi] lea a approuvé #12".into(), ..Default::default() };
        assert!(!bot_expandable(&short, &bot_summary(&short).0, 90));
        // Une ligne plus longue que la place disponible : dépliable.
        let one = Post {
            message: "[glpi] Nouvelle pull request #12 « Refonte complète du moteur de recherche » ouverte par lea"
                .into(),
            ..Default::default()
        };
        assert!(!bot_expandable(&one, &bot_summary(&one).0, 120));
        assert!(bot_expandable(&one, &bot_summary(&one).0, 40));
        let long = Post {
            message: "#### Titre\n##### [glpi#12](https://x) nouvelle PR\n\nCorps de la PR".into(),
            ..Default::default()
        };
        assert!(bot_expandable(&long, &bot_summary(&long).0, 90));
        // Un numéro « #18342 » n'est pas un titre Markdown.
        let pr = Post { message: "[glpi] #18342 Refonte".into(), ..Default::default() };
        assert_eq!(bot_summary(&pr).0, "[glpi] #18342 Refonte");
        let titre = Post { message: "#### Titre".into(), ..Default::default() };
        assert_eq!(bot_summary(&titre).0, "Titre");
    }
}

/// Width of a line of interface text at `size`, as the text system shapes it.
/// What happened to an issue or a pull request, in a couple of words.
fn code_event_label(kind: CodeEventKind) -> String {
    match kind {
        CodeEventKind::IssueOpened => t!("code_event.issue_opened"),
        CodeEventKind::IssueClosed => t!("code_event.issue_closed"),
        CodeEventKind::IssueReopened => t!("code_event.issue_reopened"),
        CodeEventKind::PrOpened => t!("code_event.pr_opened"),
        CodeEventKind::PrDraft => t!("code_event.pr_draft"),
        CodeEventKind::PrMerged => t!("code_event.pr_merged"),
        CodeEventKind::PrClosed => t!("code_event.pr_closed"),
        CodeEventKind::PrReopened => t!("code_event.pr_reopened"),
    }
    .to_string()
}

/// Width of the widest of these labels, measured once per language and font.
fn code_event_label_width(cx: &App) -> f32 {
    thread_local! {
        static WIDTH: std::cell::RefCell<Option<(String, SharedString, f32)>> = const { std::cell::RefCell::new(None) };
    }
    let (locale, family) = (rust_i18n::locale().to_string(), cx.theme().font_family.clone());
    WIDTH.with_borrow_mut(|cached| match cached {
        Some((l, f, width)) if *l == locale && *f == family => *width,
        _ => {
            let width = CodeEventKind::ALL
                .iter()
                .map(|kind| text_width(&code_event_label(*kind), fonts::CAPTION, cx))
                .fold(0., f32::max)
                .ceil();
            *cached = Some((locale, family, width));
            width
        }
    })
}

fn text_width(text: &str, size: f32, cx: &App) -> f32 {
    let run = TextRun {
        len: text.len(),
        font: font(cx.theme().font_family.clone()),
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    WindowTextSystem::new(cx.text_system().clone()).layout_line(text, px(size), &[run], None).width / px(1.)
}

/// Chiffres d'une pastille, centrés sur leur dessin et non sur leur boîte :
/// certains glyphes (le « 1 » de Segoe UI…) ont leur encre décalée dans leur
/// largeur. Le décalage est calculé avec les mesures de la police.
fn centered_digits(text: String, size: f32, cx: &App) -> Div {
    let shift = ink_shift(&text, px(size), cx).unwrap_or_default();
    div().relative().left(shift).child(text)
}

/// Écart horizontal entre le centre de la boîte d'un texte et le centre de son encre.
fn ink_shift(text: &str, size: Pixels, cx: &App) -> Option<Pixels> {
    let system = cx.text_system();
    let mut font = font(cx.theme().font_family.clone());
    font.weight = FontWeight::BOLD;
    let id = system.resolve_font(&font);
    let (mut x, mut left, mut right) = (px(0.), None, px(0.));
    for c in text.chars() {
        let ink = system.typographic_bounds(id, size, c).ok()?;
        let advance = system.advance(id, size, c).ok()?.width;
        left.get_or_insert(x + ink.origin.x);
        right = x + ink.origin.x + ink.size.width;
        x += advance;
    }
    let shift = x / 2. - (left? + right) / 2.;
    // Au pixel entier : un décalage de moins d'un pixel serait arrondi à rien
    // à l'affichage. Garde-fou : jamais plus d'un quart de la taille du texte.
    let shift = if shift > px(0.2) {
        shift.ceil()
    } else if shift < px(-0.2) {
        shift.floor()
    } else {
        px(0.)
    };
    Some(shift.clamp(-size / 4., size / 4.))
}

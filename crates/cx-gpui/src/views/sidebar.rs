//! The sidebar: Home, Sharing, Favorites, Network (devices and servers),
//! Tags, Drives. Rows accept dropped files; the edge resizes it.

use crate::folder::{tag_uri, HOME_URI, SHARING_URI};
use crate::format::format_size;
use crate::icons::{icon, Icon};
use crate::settings::Settings;
use crate::state::{self, AppState, MenuItem};
use crate::theme::{hex, with_alpha, Theme};
use crate::ui::tooltip;
use crate::views::file_list::{drop_files, DraggedFiles};
use crate::workspace::ws;
use cx_core::Scheme;
use cx_discovery::DeviceKind;
use gpui::{div, prelude::*, px, AnyElement, App, Context, Hsla, MouseButton, SharedString, Window};
use std::collections::HashSet;

pub const TAG_COLORS: [(&str, &str); 7] =
    [("Red", "#ff3b30"), ("Orange", "#ff9500"), ("Yellow", "#ffcc00"), ("Green", "#34c759"), ("Blue", "#007aff"), ("Purple", "#af52de"), ("Gray", "#8e8e93")];

#[derive(Clone, Copy)]
pub struct SidebarResize;

struct Empty;
impl Render for Empty {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[derive(Default)]
struct Expanded(HashSet<String>);

fn norm(u: &str) -> &str {
    u.trim_end_matches('/')
}

fn go(uri: &str, new_tab: bool, cx: &mut App) {
    let uri = uri.to_string();
    ws(cx).update(cx, |w, cx| {
        if new_tab {
            w.new_tab(Some(uri), false, cx);
        } else {
            w.navigate_active(&uri, cx);
        }
    });
    crate::commands::focus_list(cx);
}

pub fn device_icon(k: DeviceKind) -> Icon {
    match k {
        DeviceKind::Mac => Icon::Laptop,
        DeviceKind::Pc | DeviceKind::Linux => Icon::Pc,
        DeviceKind::Nas => Icon::Nas,
        DeviceKind::Phone | DeviceKind::Tablet => Icon::Phone,
        _ => Icon::Server,
    }
}

/// The device's best way in: peer first, then SMB, SFTP, WebDAV, FTP.
pub fn device_target(d: &cx_discovery::Device) -> Option<String> {
    let order = [Scheme::Peer, Scheme::Smb, Scheme::Sftp, Scheme::Davs, Scheme::Dav, Scheme::Ftps, Scheme::Ftp];
    let rank = |s: Scheme| order.iter().position(|x| *x == s).unwrap_or(99);
    d.services.iter().min_by_key(|s| rank(s.scheme)).map(|s| s.uri.clone())
}

struct Row {
    id: SharedString,
    label: SharedString,
    uri: String,
    icon: RowIcon,
    title: Option<String>,
    meter: Option<f32>,
    live: bool,
    count: usize,
    indent: bool,
    dim: bool,
    menu: Option<Box<dyn Fn(&App) -> Vec<MenuItem>>>,
    expander: Option<(String, bool)>,
}

enum RowIcon {
    Icon(Icon),
    Dot(Hsla),
}

impl Row {
    fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, uri: impl Into<String>, icon: Icon) -> Row {
        Row {
            id: id.into(),
            label: label.into(),
            uri: uri.into(),
            icon: RowIcon::Icon(icon),
            title: None,
            meter: None,
            live: false,
            count: 0,
            indent: false,
            dim: false,
            menu: None,
            expander: None,
        }
    }
}

fn render_row(r: Row, current: &str, expanded: &gpui::Entity<Expanded>, cx: &App) -> AnyElement {
    let t = *Theme::get(cx);
    let is_current = norm(current) == norm(&r.uri);
    let uri = r.uri.clone();
    let uri2 = r.uri.clone();
    let droppable = !r.uri.starts_with("cx:");
    let drop_uri = r.uri.clone();
    let menu = r.menu;
    let exp = expanded.clone();
    div()
        .id(r.id.clone())
        .group("srow")
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(if t.compact { 24. } else { 28. }))
        .pl(px(if r.indent { 30. } else { 9. }))
        .pr(px(6.))
        .rounded(px(6.))
        .text_size(px(13.))
        .text_color(if r.dim { t.text3 } else { t.text })
        .when(is_current, |d| d.bg(t.pressed))
        .when(!is_current, |d| d.hover(|s| s.bg(t.hover)))
        .cursor_pointer()
        .relative()
        .when_some(r.title.clone(), |d, title| d.tooltip(tooltip(title)))
        .on_click(move |e, _, cx| go(&uri, e.modifiers().secondary(cx), cx))
        .on_mouse_down(MouseButton::Middle, move |_, _, cx| go(&uri2, true, cx))
        .when_some(menu, |d, menu| {
            d.on_mouse_down(MouseButton::Right, move |e, _, cx| {
                cx.stop_propagation();
                let items = menu(cx);
                state::open_menu(cx, items, e.position)
            })
        })
        .when(droppable, |d| {
            d.drag_over::<DraggedFiles>(move |s, _, _, _| s.bg(with_alpha(t.accent, 0.2)))
                .on_drop(move |f: &DraggedFiles, w, cx| drop_files(f, drop_uri.clone(), w, cx))
        })
        .child(
            div().flex_none().size(px(16.)).flex().items_center().justify_center().child(match r.icon {
                // Tinted with the accent, as in Finder's sidebar.
                RowIcon::Icon(i) => icon(i, px(16.), if r.dim { t.text3 } else { t.accent }).into_any_element(),
                RowIcon::Dot(c) => div().size(px(10.)).rounded_full().bg(c).into_any_element(),
            }),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(3.))
                .child(div().truncate().child(r.label))
                .when_some(r.meter, |d, m| {
                    d.child(
                        div()
                            .h(px(2.))
                            .w_full()
                            .rounded_full()
                            .bg(t.stroke)
                            .child(div().h_full().rounded_full().bg(if m > 0.95 { t.danger } else { with_alpha(t.text, 0.35) }).w(gpui::relative(m))),
                    )
                }),
        )
        .when(r.live, |d| d.child(div().flex_none().size(px(7.)).rounded_full().bg(t.live)))
        .when(r.count > 0, |d| d.child(div().flex_none().text_size(px(11.)).text_color(t.text3).child(r.count.to_string())))
        .when_some(r.expander, |d, (key, open)| {
            d.child(
                div()
                    .id(SharedString::from(format!("exp-{key}")))
                    .flex_none()
                    .p(px(3.))
                    .rounded(px(4.))
                    .hover(|s| s.bg(t.pressed))
                    .child(icon(if open { Icon::ChevronDown } else { Icon::ChevronRight }, px(11.), t.text3))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        let k = key.clone();
                        exp.update(cx, |e, cx| {
                            if !e.0.remove(&k) {
                                e.0.insert(k);
                            }
                            cx.notify();
                        });
                        // The sidebar is drawn cached; this state isn't one it observes.
                        window.refresh();
                    }),
            )
        })
        .into_any_element()
}

fn section(id: &'static str, title: &'static str, action: Option<(Icon, &'static str, fn(&mut Window, &mut App))>, cx: &App) -> AnyElement {
    let t = *Theme::get(cx);
    let collapsed = Settings::get(cx).collapsed_sections.iter().any(|s| s == id);
    div()
        .flex()
        .items_center()
        .group("sidebar-section")
        .mt(px(12.))
        .mb(px(1.))
        .child(
            div()
                .id(SharedString::from(format!("sec-{id}")))
                .flex()
                .flex_1()
                .items_center()
                .gap(px(4.))
                .px(px(9.))
                .py(px(3.))
                .rounded(px(4.))
                .text_size(px(11.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(t.text3)
                .cursor_pointer()
                .child(title)
                // The disclosure chevron only shows while hovering, as in Finder.
                .child(
                    div()
                        .opacity(if collapsed { 1. } else { 0. })
                        .group_hover("sidebar-section", |s| s.opacity(1.))
                        .child(icon(if collapsed { Icon::ChevronRight } else { Icon::ChevronDown }, px(10.), t.text3)),
                )
                .on_click(move |_, _, cx| {
                    Settings::update(cx, |d| {
                        if d.collapsed_sections.iter().any(|s| s == id) {
                            d.collapsed_sections.retain(|s| s != id);
                        } else {
                            d.collapsed_sections.push(id.to_string());
                        }
                    })
                }),
        )
        .when_some(action, |d, (i, label, run)| {
            d.child(
                div()
                    .id(SharedString::from(format!("sec-act-{id}")))
                    .p(px(4.))
                    .rounded(px(4.))
                    .hover(|s| s.bg(t.hover))
                    .cursor_pointer()
                    .tooltip(tooltip(label))
                    .child(icon(i, px(13.), t.text2))
                    .on_click(move |_, w, cx| run(w, cx)),
            )
        })
        .into_any_element()
}

fn bookmark_menu(uri: String) -> Box<dyn Fn(&App) -> Vec<MenuItem>> {
    Box::new(move |_| {
        let (u1, u2, u3) = (uri.clone(), uri.clone(), uri.clone());
        vec![
            MenuItem::new("Open in new tab", move |_, cx| go(&u1, true, cx)).icon(Icon::Plus),
            MenuItem::new("Rename…", move |_, cx| {
                let u = u2.clone();
                let name = Settings::get(cx).bookmarks.iter().find(|b| b.uri == u).map(|b| b.name.clone()).unwrap_or_default();
                crate::dialogs::prompt(cx, "Rename favorite".into(), format!("Name shown in the sidebar for {}", crate::format::uri_to_path(&u)), name, "Rename".into(), move |n, _, cx| {
                    let u = u.clone();
                    Settings::update(cx, |d| {
                        for b in d.bookmarks.iter_mut().filter(|b| b.uri == u) {
                            b.name = n.clone();
                        }
                    })
                });
            })
            .icon(Icon::Rename),
            MenuItem::new("Remove from Favorites", move |_, cx| {
                let u = u3.clone();
                Settings::update(cx, |d| d.bookmarks.retain(|b| b.uri != u))
            })
            .icon(Icon::Close),
        ]
    })
}

fn server_menu(uri: String, saved: bool) -> Box<dyn Fn(&App) -> Vec<MenuItem>> {
    Box::new(move |_| {
        let (u1, u2, u3, u4) = (uri.clone(), uri.clone(), uri.clone(), uri.clone());
        let mut v = vec![
            MenuItem::new("Open in new tab", move |_, cx| go(&u1, true, cx)).icon(Icon::Plus),
            MenuItem::new("Sign in as another user…", move |w, cx| crate::dialogs::sign_in::show(u2.clone(), None, w, cx)).icon(Icon::User),
        ];
        if saved {
            v.push(
                MenuItem::new("Rename…", move |_, cx| {
                    let u = u3.clone();
                    let name = Settings::get(cx).servers.iter().find(|s| s.uri == u).map(|s| s.name.clone()).unwrap_or_default();
                    crate::dialogs::prompt(cx, "Rename server".into(), format!("Name shown in the sidebar for {u}"), name, "Rename".into(), move |n, _, cx| {
                        let u = u.clone();
                        Settings::update(cx, |d| {
                            for s in d.servers.iter_mut().filter(|s| s.uri == u) {
                                s.name = n.clone();
                            }
                        })
                    });
                })
                .icon(Icon::Rename),
            );
            v.push(
                MenuItem::new("Remove", move |_, cx| {
                    let u = u4.clone();
                    Settings::update(cx, |d| d.servers.retain(|s| s.uri != u))
                })
                .icon(Icon::Trash)
                .danger(),
            );
        }
        v
    })
}

/// The sidebar's width (the root lays it out before drawing it).
pub fn width(cx: &App) -> f32 {
    Settings::get(cx).sidebar_width.clamp(170., 360.)
}

pub fn render(window: &mut Window, cx: &mut App) -> AnyElement {
    let t = *Theme::get(cx);
    let expanded = window.use_keyed_state("sidebar-expanded", cx, |_, _| Expanded::default());
    let s = Settings::get(cx).clone();
    let width = width(cx);
    let collapsed = |id: &str| s.collapsed_sections.iter().any(|x| x == id);
    let (places, current) = {
        let w = ws(cx).read(cx);
        let src = w.active_tab(cx).source(cx);
        (w.places.clone(), src.info.as_ref().map(|i| i.uri.clone()).unwrap_or_else(|| src.uri.clone()))
    };
    let devices = AppState::get(cx).devices.read(cx);
    let peer = devices.peer.clone();
    let nearby = devices.list.clone();
    let scanning = devices.scanning;
    let exp = expanded.read(cx).0.clone();

    let mut rows: Vec<AnyElement> = vec![];
    let mut push = |r: Row, cx: &App| rows.push(render_row(r, &current, &expanded, cx));
    if let Some(p) = &places {
        push(Row::new("home-page", "Home", HOME_URI, Icon::Home), cx);
        push(Row::new("user-home", p.home.name.clone(), p.home.uri.clone(), Icon::User), cx);
        let mut sharing = Row::new("sharing", "Sharing", SHARING_URI, Icon::Share);
        if let Some(ps) = &peer {
            sharing.title = Some(if ps.enabled { format!("Sharing {}", crate::format::plural(ps.shares.len(), "folder", "folders")) } else { "Sharing is off".into() });
            sharing.count = if ps.enabled { ps.shares.len() } else { 0 };
        }
        push(sharing, cx);
    }
    let mut out: Vec<AnyElement> = std::mem::take(&mut rows);

    if let Some(p) = &places {
        out.push(section("fav", "Favorites", None, cx));
        if !collapsed("fav") {
            for f in &p.favorites {
                let ic = Icon::from_key(f.icon).unwrap_or(Icon::Folder);
                out.push(render_row(Row::new(SharedString::from(format!("fav-{}", f.uri)), f.name.clone(), f.uri.clone(), ic), &current, &expanded, cx));
            }
            for b in &s.bookmarks {
                let mut r = Row::new(SharedString::from(format!("bm-{}", b.uri)), b.name.clone(), b.uri.clone(), Icon::Star);
                r.title = Some(format!("{} — {}", b.name, crate::format::uri_to_path(&b.uri)));
                r.menu = Some(bookmark_menu(b.uri.clone()));
                out.push(render_row(r, &current, &expanded, cx));
            }
        }

        out.push(section("net", "Network", Some((Icon::Plus, "Connect to server…", |w, cx| crate::dialogs::connect::show(None, w, cx))), cx));
        if !collapsed("net") {
            for srv in &s.servers {
                let cloud = ["gdrive:", "dropbox:", "onedrive:", "s3:"].iter().any(|p| srv.uri.starts_with(p));
                let mut r = Row::new(SharedString::from(format!("srv-{}", srv.uri)), srv.name.clone(), srv.uri.clone(), if cloud { Icon::Cloud } else { Icon::Server });
                r.title = Some(srv.uri.clone());
                r.menu = Some(server_menu(srv.uri.clone(), true));
                out.push(render_row(r, &current, &expanded, cx));
            }
            // One row per name: the same machine can show up twice (say over
            // the LAN and the tailnet before discovery merges them).
            let mut shown: Vec<&cx_discovery::Device> = Vec::new();
            for d in nearby.iter().filter(|d| !d.is_self() && device_target(d).is_some()) {
                let better = |a: &cx_discovery::Device, b: &cx_discovery::Device| (a.is_online(), a.shares.len()) > (b.is_online(), b.shares.len());
                match shown.iter_mut().find(|s| s.name.eq_ignore_ascii_case(&d.name)) {
                    Some(s) if better(d, s) => *s = d,
                    Some(_) => {}
                    None => shown.push(d),
                }
            }
            for d in shown {
                let Some(target) = device_target(d) else { continue };
                let offline = !d.is_online();
                let open = exp.contains(&d.id);
                let mut r = Row::new(SharedString::from(format!("dev-{}", d.id)), d.name.clone(), target.clone(), device_icon(d.kind));
                r.dim = offline;
                r.title = Some(format!("{}{}{}", d.name, if d.tailnet.is_some() { " · tailnet" } else { "" }, if offline { " · offline" } else { "" }));
                if !d.shares.is_empty() {
                    r.expander = Some((d.id.clone(), open));
                }
                let t2 = target.clone();
                r.menu = Some(Box::new(move |_| {
                    let u = t2.clone();
                    vec![MenuItem::new("Open in new tab", move |_, cx| go(&u, true, cx)).icon(Icon::Plus)]
                }));
                out.push(render_row(r, &current, &expanded, cx));
                if open {
                    for sh in &d.shares {
                        let mut r = Row::new(SharedString::from(format!("sh-{}", sh.uri)), sh.name.clone(), sh.uri.clone(), Icon::Folder);
                        r.indent = true;
                        out.push(render_row(r, &current, &expanded, cx));
                    }
                }
            }
            if s.servers.is_empty() && nearby.iter().all(|d| d.is_self()) {
                out.push(
                    div()
                        .id("scan-hint")
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(5.))
                        .text_size(px(12.))
                        .text_color(t.text3)
                        .hover(|s| s.bg(t.hover))
                        .cursor_pointer()
                        .child(if scanning { "Looking for devices…" } else { "No devices found yet — scan" })
                        .on_click(|_, _, cx| {
                            let d = AppState::get(cx).devices.clone();
                            d.update(cx, |d, cx| d.scan(cx))
                        })
                        .into_any_element(),
                );
            }
        }

        out.push(section("tags", "Tags", None, cx));
        if !collapsed("tags") {
            for (name, color) in TAG_COLORS {
                let mut r = Row::new(SharedString::from(format!("tag-{name}")), name, tag_uri(name), Icon::Tag);
                r.icon = RowIcon::Dot(hex(color));
                out.push(render_row(r, &current, &expanded, cx));
            }
        }

        out.push(section("drives", "Drives", None, cx));
        if !collapsed("drives") {
            for v in &p.volumes {
                let mut r = Row::new(SharedString::from(format!("vol-{}", v.uri)), v.name.clone(), v.uri.clone(), if v.removable { Icon::External } else { Icon::Drive });
                // Disk images and other read-only volumes report no free space; a full bar there means nothing.
                if v.total > 0 && v.free > 0 {
                    r.meter = Some(1. - v.free as f32 / v.total as f32);
                    r.title = Some(format!("{} free of {}", format_size(v.free), format_size(v.total)));
                }
                out.push(render_row(r, &current, &expanded, cx));
            }
        }
    }

    div()
        .id("sidebar")
        .relative()
        .flex_none()
        .w(px(width))
        .h_full()
        .bg(t.sidebar)
        .child(div().id("sidebar-scroll").size_full().overflow_y_scroll().px(px(6.)).pt(px(8.)).pb(px(12.)).flex().flex_col().gap(px(1.)).children(out))
        .child(
            div()
                .id("sidebar-grip")
                .absolute()
                .top_0()
                .bottom_0()
                .right(px(-3.))
                .w(px(6.))
                .cursor_col_resize()
                .on_drag(SidebarResize, |_, _, _, cx| cx.new(|_| Empty))
                .on_drag_move(|e: &gpui::DragMoveEvent<SidebarResize>, _, cx| {
                    let x = f32::from(e.event.position.x).round().clamp(170., 360.);
                    if (Settings::get(cx).sidebar_width - x).abs() >= 1. {
                        Settings::update(cx, |d| d.sidebar_width = x);
                    }
                }),
        )
        .into_any_element()
}

use super::*;
use xfm_core::tr;

struct Item {
    name: String,
    icon: &'static str,
    key: OptionKey,
    visible: bool,
    detail: String,
}

fn children(main: &Workspace, group: &str) -> Vec<Item> {
    let mut items = Vec::new();
    let sidebar = |key: String, name, icon, detail| Item {
        visible: !main.desktop.view.hidden_sidebar.contains(&key),
        key: OptionKey::Sidebar(key),
        name,
        icon,
        detail,
    };
    let common = |key, name, icon| Item {
        visible: !main.hidden_common_places.iter().any(|s| s == key),
        key: OptionKey::Common(key),
        name,
        icon,
        detail: String::new(),
    };
    match group {
        "favorites" => {
            for f in main.favorites.items() {
                items.push(sidebar(
                    sidebar_key("favorite", &f.path),
                    f.name.clone(),
                    "star",
                    f.path.display().to_string(),
                ));
            }
        }
        "common" => {
            for (key, symbol, label) in crate::sidebar::SYSTEM_PLACES {
                if key != "dashboard" || main.desktop.dashboard.enabled {
                    items.push(common(key, tr(label).into(), symbol));
                }
            }
            for place in &main.browser.places {
                if let Some(key) = preference_key(place.kind) {
                    let (symbol, label) = place_label(place);
                    items.push(common(key, label, symbol));
                }
            }
        }
        "cloud" => {
            for row in &main.browser.clouds.rows {
                items.push(sidebar(
                    sidebar_key("cloud", &row.path),
                    row.label.clone(),
                    "cloud",
                    row.path.display().to_string(),
                ));
            }
        }
        "network" => {
            for profile in &main.desktop.bucket_profiles {
                items.push(sidebar(
                    format!("connection:{}", profile.id),
                    profile.label.clone(),
                    "cloud",
                    if profile.file_service {
                        profile.bucket.clone()
                    } else if profile.r2 {
                        "R2".into()
                    } else {
                        "S3".into()
                    },
                ));
            }
            for path in crate::sidebar::network_mounts(main) {
                items.push(sidebar(
                    sidebar_key("share", path),
                    path.display().to_string(),
                    "disk",
                    String::new(),
                ));
            }
        }
        #[cfg(windows)]
        "portable" => {
            for device in &main.browser.portable {
                items.push(sidebar(
                    sidebar_key("portable", std::path::Path::new(&device.id)),
                    crate::sidebar::portable_label(&device.name, &device.id),
                    "tablet",
                    String::new(),
                ));
            }
        }
        "volumes" => {
            for place in main
                .browser
                .places
                .iter()
                .filter(|p| p.kind == PlaceKind::Volume)
            {
                let path = place.path.display().to_string();
                let name = place
                    .volume_name
                    .as_ref()
                    .filter(|s| !s.is_empty() && **s != path)
                    .map_or_else(|| path.clone(), |s| format!("{s} ({path})"));
                items.push(sidebar(
                    sidebar_key("volume", &place.path),
                    name,
                    "disk",
                    String::new(),
                ));
            }
        }
        _ => {}
    }
    items
}

impl Settings {
    fn sidebar_switch(&self, key: OptionKey, on: bool, cx: &Context<Self>) -> Switch {
        Switch::new(SharedString::from(format!("sidebar-{key:?}")))
            .small()
            .checked(on)
            .on_click(cx.listener(move |this, value, w, cx| {
                this.apply(Change::View(key.clone(), *value), w, cx)
            }))
    }

    pub(super) fn sidebar_tree(&self, main: &Workspace, p: Palette, cx: &Context<Self>) -> Div {
        let opts = &main.desktop.view;
        let mut tree = div().flex().flex_col();
        for (key, label) in GROUPS
            .iter()
            .copied()
            .filter(|(key, _)| *key != "tags" || !main.desktop.quick_tools.disable_tags)
            .chain(
                (!opts.hide_collection && !opts.collection_in_tools)
                    .then_some(("station", "文件驿站")),
            )
        {
            let items = children(main, key);
            let enabled = !opts.hidden_sidebar.contains(key);
            let network = key == "network";
            let grouped = opts.network_group_visible();
            let can_expand = enabled && !items.is_empty() && (!network || grouped);
            let expanded = can_expand && self.sidebar_expanded.contains(key);
            let count = items.iter().filter(|item| item.visible).count();
            let symbol = match key {
                "favorites" => "star",
                "common" => "folder",
                "cloud" => "cloud",
                "portable" => "tablet",
                "network" => "database",
                "station" => "collection",
                "tags" => "tag",
                _ => "disk",
            };
            let heading = div()
                .flex()
                .items_center()
                .gap(theme::GAP)
                .h(px(38.))
                .px(theme::INSET)
                .bg(p.header)
                .child(
                    div()
                        .id(SharedString::from(format!("options-{key}")))
                        .flex()
                        .items_center()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .gap(theme::GAP)
                        .text_color(if enabled { p.text } else { p.muted })
                        .child(div().w(px(14.)).when(can_expand, |d| {
                            d.child(icon(if expanded { "down" } else { "chevron" }).size(px(14.)))
                        }))
                        .child(icon(symbol).size(px(16.)))
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tr(label)),
                        )
                        .when(can_expand, |d| {
                            d.cursor_pointer()
                                .hover(|s| s.text_color(p.accent))
                                .child(
                                    div()
                                        .text_size(theme::SMALL_TEXT)
                                        .text_color(p.muted)
                                        .child(format!("{count}/{}", items.len())),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.sidebar_expanded.remove(key) {
                                        this.sidebar_expanded.insert(key);
                                    }
                                    cx.notify();
                                }))
                        }),
                )
                .when(
                    network && enabled && !opts.hidden_sidebar.contains("volumes"),
                    |d| {
                        d.child(
                            RadioGroup::horizontal("sidebar-network-mode")
                                .children(
                                    [tr("小图标"), tr("独立分组")]
                                        .map(|name| Radio::new(name).small().label(name)),
                                )
                                .selected_index(Some(usize::from(grouped)))
                                .on_click(cx.listener(|this, index, w, cx| {
                                    if *index == 1 {
                                        this.sidebar_expanded.insert("network");
                                    }
                                    this.apply(
                                        Change::View(OptionKey::NetworkGroup, *index == 1),
                                        w,
                                        cx,
                                    )
                                })),
                        )
                    },
                )
                .child(self.sidebar_switch(OptionKey::Sidebar(key.into()), enabled, cx));
            tree = tree.child(divider(p)).child(heading);
            if expanded {
                let mut body = div()
                    .ml(px(19.))
                    .border_l_1()
                    .border_color(p.border)
                    .my(px(3.));
                for item in items {
                    let toggle = self.sidebar_switch(item.key, item.visible, cx);
                    body = body.child(
                        div()
                            .flex()
                            .items_center()
                            .h(px(30.))
                            .gap(theme::GAP)
                            .pl(px(18.))
                            .pr(theme::INSET)
                            .hover(|s| s.bg(p.hover))
                            .child(icon(item.icon).size(px(14.)))
                            .child(
                                div()
                                    .truncate()
                                    .text_color(if item.visible { p.text } else { p.muted })
                                    .child(item.name),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(theme::SMALL_TEXT)
                                    .text_color(p.muted)
                                    .child(item.detail),
                            )
                            .child(toggle),
                    );
                }
                tree = tree.child(body);
            }
        }
        tree
    }
}

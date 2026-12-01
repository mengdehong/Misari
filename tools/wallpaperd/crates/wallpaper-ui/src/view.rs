use crate::{
    App, AssetSize, Message, Page, RemoteLoad, Zoom, array, color_picker,
    controls::{Controls, InputValue, choice, space},
    desktop::Desktop,
    engine::{DEFAULT_UI_SCALE, MAX_UI_SCALE, MIN_UI_SCALE},
    filters::{GROUPS, Group},
    icons::{Icon, icon},
    motion, palette, strv,
};
use gpui::{
    Animation, AnimationExt, AnyElement, Context, Div, ObjectFit, ScrollHandle, Size, StyledImage,
    Window, canvas, div, img, prelude::*, relative, rems, rgb, rgba,
};
use gpui_component::{
    Disableable, Selectable, Sizable,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    scroll::ScrollableElement,
    slider::SliderState,
    switch::Switch,
};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

const COLUMN_GAP: f32 = 16.0;
const ROW_GAP: f32 = 22.0;
const GRID_BOTTOM: f32 = 148.0;
const CARD_PADDING: f32 = 5.0;
const CARD_GAP: f32 = 10.0;
const CARD_INFO_HEIGHT: f32 = 40.0;

#[derive(Clone, Copy)]
pub struct Grid {
    pub columns: usize,
    preview_height: f32,
    size: Size<f32>,
}

impl Grid {
    pub fn new(size: Size<f32>) -> Self {
        let columns = ((size.width + COLUMN_GAP) / (270.0 + COLUMN_GAP))
            .floor()
            .max(1.0) as usize;
        let card_width = (size.width + COLUMN_GAP) / columns as f32 - COLUMN_GAP;
        Self {
            columns,
            preview_height: (card_width - 2.0 * CARD_PADDING).max(1.0) * 9.0 / 16.0,
            size,
        }
    }

    pub fn row_stride(self) -> f32 {
        self.preview_height + CARD_INFO_HEIGHT + CARD_GAP + 2.0 * CARD_PADDING + ROW_GAP
    }

    pub fn visible_rows(self, offset: f32) -> std::ops::Range<usize> {
        let stride = self.row_stride();
        let height = (self.size.height - GRID_BOTTOM).max(1.0);
        let first = (offset / stride).floor() as usize;
        let end = ((offset + height) / stride).ceil() as usize;
        first..end
    }

    pub fn page_size(self) -> usize {
        self.visible_rows(0.0).end * self.columns
    }

    pub fn max_offset(self, count: usize) -> f32 {
        let rows = count.div_ceil(self.columns) as f32;
        (rows * self.row_stride() - ROW_GAP + GRID_BOTTOM - self.size.height).max(0.0)
    }
}

fn rem(n: f32) -> gpui::Rems {
    rems(n / 16.0)
}

fn text(label: impl Into<gpui::SharedString>, size: f32) -> Div {
    div().text_size(rem(size)).child(label.into())
}

fn muted(label: impl Into<gpui::SharedString>) -> Div {
    text(label, 12.0).text_color(rgb(palette::MUTED))
}

fn row(gap: f32) -> Div {
    div().flex().items_center().gap(rem(gap))
}

fn column(gap: f32) -> Div {
    div().flex().flex_col().gap(rem(gap))
}

fn panel() -> Div {
    div()
        .rounded(rem(20.0))
        .border_1()
        .border_color(rgba(palette::LINE))
}

fn card() -> Div {
    div().bg(rgb(palette::CARD)).rounded(rem(12.0))
}

fn rule() -> Div {
    div()
        .w_full()
        .h(gpui::px(1.0))
        .flex_shrink_0()
        .bg(rgba(palette::LINE))
}

fn badge(label: impl Into<gpui::SharedString>) -> Div {
    muted(label)
        .text_size(rem(10.0))
        .px(rem(8.0))
        .py(rem(3.0))
        .rounded_full()
        .bg(rgba(0x717c9228))
}

fn fade(element: Div, id: impl Into<gpui::ElementId>) -> AnyElement {
    if motion::reduced() {
        element.into_any_element()
    } else {
        element
            .with_animation(
                id,
                Animation::new(Duration::from_millis(220)).with_easing(motion::smoothstep),
                |element, progress| element.opacity(progress),
            )
            .into_any_element()
    }
}

pub fn kind_label(kind: &str) -> &'static str {
    match kind {
        "image" => "图片",
        "video" | "we_video" => "视频",
        "gif" => "动图",
        "shader" => "着色器",
        "scene" | "we_scene" => "场景",
        "web" | "we_web" => "网页",
        "application" | "we_application" => "应用",
        _ => "壁纸",
    }
}

fn preview(app: &App, item: &Value, height: f32, animated: bool) -> AnyElement {
    let frame = div()
        .relative()
        .w_full()
        .h(rem(height))
        .overflow_hidden()
        .rounded(rem(7.0));
    match app.previews.get(item) {
        Some(Some(image)) => {
            let size = image.size(0);
            let cover = item["cover_previews"].is_array();
            let fit =
                if cover && !crate::services::fills_cover(size.width.into(), size.height.into()) {
                    ObjectFit::ScaleDown
                } else {
                    ObjectFit::Cover
                };
            let contents = div().size_full().child(
                img(image.clone())
                    .size_full()
                    .rounded(rem(7.0))
                    .object_fit(fit),
            );
            let contents = if animated {
                fade(contents, ("preview", image.id.0))
            } else {
                contents.into_any_element()
            };
            frame
                .when(cover, |frame| frame.bg(rgb(palette::BG)))
                .child(contents)
                .into_any_element()
        }
        entry => frame
            .bg(rgb(palette::CARD))
            .flex()
            .items_center()
            .justify_center()
            .when(entry.is_some() || app.previews.finished(item), |frame| {
                frame.child(muted(if entry.is_some() {
                    "预览暂不可用"
                } else {
                    "暂无预览"
                }))
            })
            .into_any_element(),
    }
}

fn loading(accent: gpui::Hsla) -> AnyElement {
    use gpui::{Bounds, fill, point, px, size};
    let ring = move |turn: f32| {
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let center = bounds.center();
                let diameter = bounds.size.width;
                let radius = diameter * (26.0 / 64.0);
                let dot_radius = diameter * (2.5 / 64.0);
                for dot in 0..16 {
                    let angle = (turn + dot as f32 / 16.0) * std::f32::consts::TAU
                        - std::f32::consts::FRAC_PI_2;
                    let (sin, cos) = angle.sin_cos();
                    let bounds = Bounds::new(
                        center + point(radius * cos - dot_radius, radius * sin - dot_radius),
                        size(dot_radius * 2.0, dot_radius * 2.0),
                    );
                    let mut quad = fill(
                        bounds,
                        accent.opacity(0.15 + 0.85 * (dot as f32 / 15.0).powi(2)),
                    );
                    quad.corner_radii = gpui::Corners::all(dot_radius.max(px(0.0)));
                    window.paint_quad(quad);
                }
            },
        )
        .size_full()
    };
    let indicator = div().size(rem(64.0));
    let indicator = if motion::reduced() {
        indicator.child(ring(0.0)).into_any_element()
    } else {
        indicator
            .with_animation(
                "loading-indicator",
                Animation::new(Duration::from_millis(1200))
                    .repeat()
                    .with_max_fps(60.0),
                move |element, progress| element.child(ring(progress)),
            )
            .into_any_element()
    };
    column(18.0)
        .size_full()
        .items_center()
        .justify_center()
        .child(indicator)
        .child(text("正在载入壁纸", 17.0))
        .into_any_element()
}

fn scroll(id: &'static str, handle: &ScrollHandle) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .track_scroll(handle)
        .overflow_y_scroll()
        .min_h_0()
        .flex_1()
}

struct View<'a, 'cx> {
    app: &'a App,
    controls: &'a mut Controls,
    window: &'a mut Window,
    cx: &'a mut Context<'cx, Desktop>,
    grid_scroll: &'a ScrollHandle,
    page_scroll: &'a ScrollHandle,
    detail_scroll: &'a ScrollHandle,
    queue_scroll: &'a ScrollHandle,
    filter_scroll: &'a ScrollHandle,
}

pub(crate) fn render(
    desktop: &mut Desktop,
    window: &mut Window,
    cx: &mut Context<Desktop>,
) -> AnyElement {
    let show_detail = desktop.model.selected.is_some()
        && matches!(
            desktop.model.page,
            Page::Library | Page::Discover | Page::Workshop | Page::Playlists
        );
    let focus = desktop.focus.clone();
    let mut view = View {
        app: &desktop.model,
        controls: &mut desktop.controls,
        window,
        cx,
        grid_scroll: &desktop.grid_scroll,
        page_scroll: &desktop.page_scroll,
        detail_scroll: &desktop.detail_scroll,
        queue_scroll: &desktop.queue_scroll,
        filter_scroll: &desktop.filter_scroll,
    };
    view.controls.begin();
    let sidebar = view.sidebar();
    let detail = show_detail.then(|| view.detail());
    let content = match view.app.page {
        Page::Library | Page::Discover | Page::Workshop => view.browser(),
        Page::Downloads => view.downloads(),
        Page::Playlists => view.playlists(),
        Page::Displays => view.displays(),
        Page::Settings => view.settings(),
    };
    let playback = view.playback();
    let center = panel()
        .flex_1()
        .min_w_0()
        .h_full()
        .relative()
        .overflow_hidden()
        .bg(rgb(palette::CANVAS))
        .child(content)
        .child(
            div()
                .absolute()
                .left(rem(18.0))
                .right(rem(18.0))
                .bottom(rem(18.0))
                .flex()
                .justify_center()
                .child(playback),
        );
    let mut app = div()
        .relative()
        .size_full()
        .font_family("Noto Sans CJK SC")
        .text_size(rem(14.0))
        .text_color(rgb(palette::TEXT))
        .bg(rgb(palette::BG))
        .track_focus(&focus);
    if let Some(image) = &view.app.ambient {
        app = app.child(
            img(image.clone())
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Fill),
        );
    }
    app = app.child(
        row(10.0)
            .size_full()
            .p(rem(12.0))
            .child(sidebar)
            .child(center)
            .children(detail),
    );
    if let Some(notice) = &view.app.notice {
        let notice_card = panel()
            .absolute()
            .right(rem(20.0))
            .top(rem(20.0))
            .w(rem(420.0))
            .p(rem(12.0))
            .bg(if notice.error {
                rgb(0x401a21).into()
            } else {
                palette::glass()
            })
            .child(
                row(14.0)
                    .child(icon(if notice.error {
                        Icon::CircleAlert
                    } else {
                        Icon::Check
                    }))
                    .child(text(notice.message.clone(), 13.0).flex_1())
                    .child(view.icon_button(
                        "dismiss-notice",
                        Icon::X,
                        "关闭提示",
                        Some(Message::Dismiss),
                    )),
            );
        app = app.child(fade(notice_card, format!("notice-{:?}", notice.expires_at)));
    }
    view.controls.end();
    app.into_any_element()
}

impl View<'_, '_> {
    fn button(&mut self, id: &str, message: Option<Message>) -> Button {
        let focus = self.controls.focus_handle(id, self.cx);
        Button::new(id.to_owned())
            .secondary()
            .small()
            .h(rem(36.0))
            .px(rem(13.0))
            .rounded(self.window.rem_size() * (11.0 / 16.0))
            .track_focus(&focus)
            .disabled(message.is_none())
            .when_some(message, |button, message| {
                button.on_click(self.cx.listener(move |desktop, _, window, cx| {
                    desktop.dispatch(message.clone(), window, cx);
                }))
            })
    }

    fn action(
        &mut self,
        id: &str,
        label: impl Into<gpui::SharedString>,
        message: Message,
    ) -> Button {
        self.button(id, Some(message)).label(label)
    }

    fn primary(&mut self, id: &str, label: &str, message: Message, enabled: bool) -> Button {
        self.button(id, enabled.then_some(message))
            .primary()
            .label(label.to_owned())
    }

    fn icon_button(
        &mut self,
        id: &str,
        glyph: Icon,
        label: &str,
        message: Option<Message>,
    ) -> Button {
        self.button(id, message)
            .rounded(self.window.rem_size() * 1.25)
            .size(rem(38.0))
            .p_0()
            .child(icon(glyph))
            .tooltip(label.to_owned())
            .accessibility_label(label.to_owned())
    }

    fn input(
        &mut self,
        id: &str,
        placeholder: &str,
        value: &str,
        change: impl Fn(String) -> Message + 'static,
        submit: Option<Message>,
    ) -> gpui_component::input::Input {
        self.controls.input(
            id,
            InputValue {
                placeholder,
                text: value,
            },
            change,
            submit,
            self.window,
            self.cx,
        )
    }

    fn dropdown<T: ToString>(
        &self,
        id: &str,
        value: &str,
        options: impl IntoIterator<Item = T>,
        message: impl Fn(T) -> Message,
    ) -> AnyElement {
        choice(
            id,
            value,
            options
                .into_iter()
                .map(|value| (value.to_string(), message(value))),
            self.cx,
        )
    }

    fn output(&self, id: &str) -> AnyElement {
        let outputs = std::iter::once("全部显示器".to_owned()).chain(
            self.app.state["outputs"]
                .as_object()
                .into_iter()
                .flat_map(|outputs| outputs.keys().cloned()),
        );
        self.dropdown(id, &self.app.output, outputs, Message::Output)
    }

    fn check(
        &self,
        id: &str,
        label: impl Into<gpui::SharedString>,
        checked: bool,
        message: impl Fn(bool) -> Message + 'static,
    ) -> Checkbox {
        let view = self.cx.weak_entity();
        Checkbox::new(id.to_owned())
            .label(label.into())
            .checked(checked)
            .on_change(move |checked, window, cx| {
                let _ = view.update(cx, |desktop, cx| {
                    desktop.dispatch(message(*checked), window, cx)
                });
            })
    }

    fn empty(
        &mut self,
        title: &str,
        description: &str,
        action: Option<(&str, Message)>,
    ) -> AnyElement {
        column(12.0)
            .flex_1()
            .w_full()
            .items_center()
            .justify_center()
            .py(rem(30.0))
            .child(icon(Icon::Image).text_color(rgb(palette::MUTED)))
            .child(text(title.to_owned(), 19.0))
            .child(muted(description.to_owned()))
            .when_some(action, |body, (label, message)| {
                body.child(self.action("empty-action", label.to_owned(), message))
            })
            .into_any_element()
    }

    fn sidebar(&mut self) -> AnyElement {
        let app = self.app;
        if app.filters_open && matches!(app.page, Page::Library | Page::Discover | Page::Workshop) {
            let filters = self.filters();
            return fade(filters, "filters-entrance");
        }
        let collapsed = app.sidebar_collapsed;
        let toggle = self
            .icon_button(
                "sidebar-toggle",
                if collapsed {
                    Icon::PanelLeftOpen
                } else {
                    Icon::PanelLeftClose
                },
                if collapsed {
                    "展开导航"
                } else {
                    "折叠导航"
                },
                Some(Message::ToggleSidebar),
            )
            .ghost()
            .size(rem(28.0));
        let mut nav = column(8.0).size_full().child(
            row(6.0)
                .w_full()
                .mb(rem(18.0))
                .when(!collapsed, |header| {
                    header.child(text("M I S A R I", 18.0).flex_1())
                })
                .child(toggle),
        );
        for (page, glyph) in [
            (Page::Library, Icon::LayoutGrid),
            (Page::Discover, Icon::Compass),
            (Page::Workshop, Icon::Globe),
            (Page::Playlists, Icon::ListMusic),
            (Page::Downloads, Icon::Download),
            (Page::Displays, Icon::Monitor),
            (Page::Settings, Icon::Settings2),
        ] {
            if page == Page::Downloads {
                nav = nav.child(space()).child(rule().opacity(0.5));
            }
            let selected = app.page == page;
            nav = nav.child(
                self.button(&format!("nav-{page:?}"), Some(Message::Navigate(page)))
                    .ghost()
                    .h(rem(
                        if page == Page::Library || page.is_remote() || page == Page::Playlists {
                            42.0
                        } else {
                            38.0
                        },
                    ))
                    .w_full()
                    .justify_start()
                    .selected(selected)
                    .when(selected, |button| button.bg(app.accent.opacity(0.13)))
                    .accessibility_label(page.title())
                    .when(collapsed, |button| {
                        button.tooltip(page.title()).justify_center().p_0()
                    })
                    .child(
                        row(10.0)
                            .w_full()
                            .when(collapsed, |label| label.justify_center())
                            .child(icon(glyph))
                            .text_color(if selected {
                                app.accent
                            } else {
                                rgb(palette::MUTED).into()
                            })
                            .when(!collapsed, |label| label.child(page.title())),
                    ),
            );
        }
        panel()
            .w(rem(if collapsed { 60.0 } else { 200.0 }))
            .h_full()
            .flex_shrink_0()
            .p(rem(if collapsed { 8.0 } else { 14.0 }))
            .bg(palette::mica())
            .child(nav)
            .into_any_element()
    }

    fn filters(&mut self) -> Div {
        let app = self.app;
        let mut sections = column(18.0);
        for group in GROUPS {
            let expanded = app.filter_sections.contains(&group);
            let count = app
                .filter_draft
                .selected
                .get(&group)
                .map_or(0, |values| values.len());
            let mut section = column(8.0).child(
                self.button(
                    &format!("filter-group-{group:?}"),
                    Some(Message::FilterSection(group)),
                )
                .ghost()
                .w_full()
                .justify_start()
                .child(
                    row(6.0)
                        .w_full()
                        .child(text(group.title(), 13.0).flex_1())
                        .when(count > 0, |header| {
                            header.child(text(count.to_string(), 11.0).text_color(app.accent))
                        })
                        .child(icon(if expanded {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        })),
                ),
            );
            if expanded {
                if group == Group::Tag {
                    section = section.child(self.input(
                        "filter-tag-search",
                        "查找标签…",
                        &app.filter_tag_search,
                        Message::FilterTagSearch,
                        None,
                    ));
                }
                let query = app.filter_tag_search.trim().to_lowercase();
                let mut chips = row(6.0).flex_wrap();
                let mut found = false;
                for &(key, label) in group.options() {
                    if app.page.is_remote()
                        && group == Group::Kind
                        && matches!(key, "Image" | "Shader")
                    {
                        continue;
                    }
                    if group == Group::Tag
                        && !query.is_empty()
                        && !label.to_lowercase().contains(&query)
                        && !key.to_lowercase().contains(&query)
                    {
                        continue;
                    }
                    found = true;
                    let selected = app.filter_draft.contains(group, key);
                    chips = chips.child(
                        self.action(
                            &format!("filter-{group:?}-{key}"),
                            label,
                            Message::EditFilter(group, key.into(), !selected),
                        )
                        .selected(selected),
                    );
                }
                section = if found {
                    section.child(chips)
                } else {
                    section.child(muted("没有匹配的标签"))
                };
            }
            sections = sections.child(section);
        }
        panel()
            .w(rem(260.0))
            .h_full()
            .flex_shrink_0()
            .p(rem(16.0))
            .bg(palette::mica())
            .child(
                column(16.0)
                    .size_full()
                    .child(
                        row(6.0)
                            .child(
                                self.icon_button(
                                    "close-filters",
                                    Icon::ChevronLeft,
                                    "返回导航",
                                    Some(Message::ShowNavigation),
                                )
                                .ghost(),
                            )
                            .child(text("筛选", 16.0)),
                    )
                    .child(
                        scroll("filters", self.filter_scroll)
                            .child(sections)
                            .vertical_scrollbar(self.filter_scroll),
                    )
                    .when(
                        app.page == Page::Discover
                            && app
                                .filter_draft
                                .tag_groups()
                                .iter()
                                .any(|group| group.len() > 1),
                        |panel| panel.child(muted("多选组合需要连接 Steam")),
                    )
                    .child(
                        row(8.0)
                            .child(
                                self.action("reset-filters", "重置", Message::ResetFilters)
                                    .ghost(),
                            )
                            .child(space())
                            .child(self.primary(
                                "apply-filters",
                                "应用",
                                Message::ApplyFilters,
                                true,
                            )),
                    ),
            )
    }

    fn browser(&mut self) -> AnyElement {
        let app = self.app;
        let remote = app.page.is_remote();
        let values = if remote {
            app.remote.iter().collect::<Vec<_>>()
        } else {
            app.filtered()
        };
        let count = values.len();
        let page_size = app.grid.page_size();
        let pages = count.div_ceil(page_size);
        let page = app.page_index.min(pages.saturating_sub(1));
        let title = row(8.0)
            .child(text(app.page.title(), 28.0).flex_1())
            .child(self.icon_button("refresh", Icon::RefreshCw, "刷新", Some(Message::Refresh)))
            .child(self.action("import-file", "导入文件", Message::Import(false)))
            .child(self.action("import-project", "导入项目", Message::Import(true)));
        let active_count = app.filters.count();
        let mut toolbar = row(8.0).w_full().min_w(rem(if app.page == Page::Workshop {
            760.0
        } else if remote {
            640.0
        } else {
            560.0
        }));
        if app.page == Page::Workshop {
            toolbar = toolbar.child(self.dropdown(
                "scope",
                &app.scope,
                ["全部作品", "已订阅", "Steam 收藏"],
                |v| Message::Scope(v.into()),
            ));
        }
        toolbar = toolbar
            .child(div().min_w(rem(160.0)).flex_1().child(self.input(
                "search",
                if remote {
                    "搜索创意工坊，按 Enter 搜索"
                } else {
                    "搜索我的壁纸…  Ctrl F"
                },
                &app.search,
                Message::Search,
                remote.then_some(Message::SearchNow),
            )))
            .child(
                self.action(
                    "toggle-filters",
                    if active_count == 0 {
                        "筛选".into()
                    } else {
                        format!("筛选 · {active_count}")
                    },
                    Message::ToggleFilters,
                )
                .selected(app.filters_open),
            );
        let sorts: &[&str] = if remote {
            &["热门", "最新", "评分最高", "订阅最多"]
        } else {
            &["名称 A–Z", "名称 Z–A", "类型"]
        };
        if remote {
            toolbar = toolbar.child(self.primary("search-now", "搜索", Message::SearchNow, true));
        }
        toolbar = toolbar.child(
            self.dropdown("sort", &app.sort, sorts.iter().copied(), |v| {
                Message::Sort(v.into())
            }),
        );
        if remote {
            match app.remote_load {
                RemoteLoad::Appending => toolbar = toolbar.child(muted("正在加载更多…")),
                RemoteLoad::AppendFailed if count > 0 => {
                    toolbar =
                        toolbar.child(self.action("retry-more", "重试加载更多", Message::RetryMore))
                }
                _ => {}
            }
        } else {
            toolbar = toolbar
                .child(self.icon_button(
                    "previous-page",
                    Icon::ArrowLeft,
                    "上一页",
                    (page > 0 && !app.loading && !app.service_busy).then_some(Message::Page(-1)),
                ))
                .child(
                    muted(format!("{} / {}", page + 1, pages.max(1)))
                        .w(rem(76.0))
                        .text_center(),
                )
                .child(
                    self.icon_button(
                        "next-page",
                        Icon::ArrowRight,
                        "下一页",
                        (page + 1 < pages && !app.loading && !app.service_busy)
                            .then_some(Message::Page(1)),
                    ),
                );
        }

        let mut body = column(16.0).size_full().p(rem(28.0)).child(title).child(
            div()
                .id("browser-toolbar")
                .min_w_0()
                .overflow_x_scroll()
                .child(toolbar),
        );
        if active_count > 0 {
            let mut chips = row(6.0).flex_wrap();
            for (&group, values) in &app.filters.selected {
                for value in values {
                    chips = chips.child(
                        self.action(
                            &format!("remove-{group:?}-{value}"),
                            group.label(value).to_owned(),
                            Message::RemoveFilter(group, value.clone()),
                        )
                        .selected(true)
                        .child(icon(Icon::X).size(rem(12.0))),
                    );
                }
            }
            body = body.child(
                chips.child(
                    self.action("clear-filters", "清除全部", Message::ClearFilters)
                        .ghost(),
                ),
            );
        }
        if app.page == Page::Discover
            && active_count == 0
            && app.search.trim().is_empty()
            && !app.recommendations.is_empty()
        {
            body = body.child(self.recommendations());
        }
        let content = if app.loading || (remote && app.remote_loading() && count == 0) {
            loading(app.accent)
        } else if count == 0 {
            let (title, description) = if remote {
                (
                    "暂时没有可显示的作品",
                    "检查 Steam 连接，或换一个关键词重新搜索。",
                )
            } else if app.catalog.is_empty() {
                (
                    "从第一张壁纸开始",
                    "会自动找到 Steam 中已下载的壁纸，也可以导入本地项目。",
                )
            } else {
                ("没有找到匹配的壁纸", "试试移除部分筛选条件，或更换关键词。")
            };
            let action = if remote && matches!(app.remote_load, RemoteLoad::AppendFailed) {
                ("重试加载更多", Message::RetryMore)
            } else if active_count > 0 {
                ("清除筛选", Message::ClearFilters)
            } else if remote {
                ("重试搜索", Message::SearchNow)
            } else {
                ("刷新资源库", Message::Refresh)
            };
            self.empty(title, description, Some(action))
        } else {
            let items = if remote {
                &values[..]
            } else {
                &values[app.library_page(count)]
            };
            self.wallpaper_grid(items, remote)
        };

        let size = app.grid.size;
        let offset = app.grid_offset;
        let scale = f32::from(app.ui_scale) / 100.0;
        let view = self.cx.weak_entity();
        let scroll = self.grid_scroll.clone();
        let measure = canvas(
            move |bounds, window, _| {
                let new_size = bounds.size.map(|value| (f32::from(value) / scale).max(1.0));
                let resized = (new_size.width - size.width).abs() >= 0.5
                    || (new_size.height - size.height).abs() >= 0.5;
                let scrolled = (-f32::from(scroll.offset().y) / scale - offset).abs() >= 0.5;
                if resized || scrolled {
                    window.on_next_frame(move |window, cx| {
                        let _ = view.update(cx, |desktop, cx| {
                            if resized {
                                desktop.dispatch(Message::GridResized(new_size), window, cx);
                            } else {
                                desktop.grid_scrolled(window, cx);
                            }
                        });
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
        .size_full();
        body.child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(content)
                .child(measure),
        )
        .into_any_element()
    }

    fn recommendations(&mut self) -> Div {
        let app = self.app;
        let mut covers = row(12.0);
        for item in app.recommendations.iter().take(3) {
            let id = strv(item, "id");
            let caption = div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .p(rem(10.0))
                .bg(palette::gradient(180.0, rgba(0x0c0e1300), rgba(0x0c0e13f5)))
                .child(text(app.local_title(item), 14.0).truncate());
            covers = covers.child(
                div().flex_1().min_w(rem(144.0)).child(
                    self.button(&format!("recommend-{id}"), Some(Message::Select(id.into())))
                        .ghost()
                        .w_full()
                        .h(rem(106.0))
                        .p_0()
                        .overflow_hidden()
                        .child(
                            div()
                                .relative()
                                .size_full()
                                .child(preview(app, item, 106.0, true))
                                .child(caption),
                        ),
                ),
            );
        }
        column(8.0)
            .child(
                row(10.0)
                    .child(text("本期精选", 15.0))
                    .child(muted("Wallpaper Engine 推荐")),
            )
            .child(
                div()
                    .id("recommendations")
                    .overflow_x_scroll()
                    .child(covers),
            )
    }

    fn wallpaper_grid(&mut self, items: &[&Value], remote: bool) -> AnyElement {
        let app = self.app;
        let layout = app.grid;
        let row_count = items.len().div_ceil(layout.columns);
        let rows = if remote {
            let visible = layout.visible_rows(app.grid_offset);
            visible.start.saturating_sub(1).min(row_count)..(visible.end + 2).min(row_count)
        } else {
            0..row_count
        };
        let focus = self.controls.focus_handle("grid", self.cx).tab_stop(false);
        self.controls.set_grid_focus(focus.clone());
        let mut content = scroll("wallpaper-grid", self.grid_scroll)
            .flex()
            .flex_col()
            .track_focus(&focus)
            .tab_stop(false)
            .on_scroll(
                self.cx
                    .listener(|_, _, window, cx| cx.on_next_frame(window, Desktop::grid_scrolled)),
            );
        if rows.start > 0 {
            content = content.child(
                div()
                    .h(rem(rows.start as f32 * layout.row_stride()))
                    .flex_shrink_0(),
            );
        }
        for index in rows.clone() {
            let start = index * layout.columns;
            let chunk = &items[start..(start + layout.columns).min(items.len())];
            let mut line = row(COLUMN_GAP).w_full().pb(rem(ROW_GAP)).flex_shrink_0();
            for item in chunk {
                line = line.child(self.wallpaper_card(item, layout.preview_height));
            }
            for _ in chunk.len()..layout.columns {
                line = line.child(space());
            }
            content = content.child(line);
        }
        if row_count > rows.end {
            content = content.child(
                div()
                    .h(rem((row_count - rows.end) as f32 * layout.row_stride()))
                    .flex_shrink_0(),
            );
        }
        content
            .pb(rem(GRID_BOTTOM - ROW_GAP))
            .vertical_scrollbar(self.grid_scroll)
            .into_any_element()
    }

    fn wallpaper_card(&mut self, item: &Value, height: f32) -> AnyElement {
        let app = self.app;
        let id = strv(item, "id");
        let selected = app.selected.as_deref() == Some(id);
        let status = if !id.starts_with("we:") && !id.starts_with("local:") {
            if item["downloaded"] == true {
                ""
            } else if item["subscribed"] == true {
                "已订阅"
            } else {
                "创意工坊"
            }
        } else if app.state["outputs"]
            .as_object()
            .is_some_and(|outputs| outputs.values().any(|v| v["current"] == id))
        {
            "正在使用"
        } else if app.favorite(id) {
            "已收藏"
        } else {
            ""
        };
        let focus = self.controls.focus_handle(&format!("asset-{id}"), self.cx);
        let message = Message::Select(id.into());
        let key_message = message.clone();
        let accent = app.accent;
        div()
            .id(format!("asset-{id}"))
            .track_focus(&focus)
            .tab_index(0)
            .role(gpui::Role::Button)
            .aria_label(app.local_title(item))
            .flex_1()
            .min_w_0()
            .rounded(rem(11.0))
            .p(rem(CARD_PADDING))
            .border_1()
            .border_color(if selected {
                accent
            } else {
                rgba(0x00000000).into()
            })
            .hover(|element| element.bg(rgba(0x717c9218)))
            .active(|element| element.bg(rgba(0x717c9240)))
            .focus(|element| element.border_color(accent))
            .cursor_pointer()
            .on_click(self.cx.listener(move |desktop, _, window, cx| {
                desktop.dispatch(message.clone(), window, cx)
            }))
            .on_key_down(self.cx.listener(
                move |desktop, event: &gpui::KeyDownEvent, window, cx| {
                    if focus.is_focused(window)
                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                    {
                        desktop.dispatch(key_message.clone(), window, cx);
                        cx.stop_propagation();
                    }
                },
            ))
            .child(
                column(CARD_GAP)
                    .child(
                        div()
                            .relative()
                            .child(preview(app, item, height, app.page != Page::Library))
                            .when(selected, |frame| {
                                frame.child(
                                    div()
                                        .absolute()
                                        .right(rem(9.0))
                                        .top(rem(9.0))
                                        .size(rem(22.0))
                                        .rounded_full()
                                        .bg(accent)
                                        .text_color(rgb(palette::BG))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(Icon::Check).size(rem(12.0))),
                                )
                            }),
                    )
                    .child(
                        column(4.0)
                            .h(rem(CARD_INFO_HEIGHT))
                            .px(rem(3.0))
                            .child(
                                row(8.0)
                                    .h(rem(22.0))
                                    .child(
                                        text(app.local_title(item), 13.0)
                                            .flex_1()
                                            .min_w_0()
                                            .truncate(),
                                    )
                                    .child(muted(kind_label(strv(item, "kind"))).flex_shrink_0()),
                            )
                            .child(text(status, 10.0).text_color(if status == "正在使用" {
                                accent
                            } else {
                                rgb(palette::MUTED).into()
                            })),
                    ),
            )
            .into_any_element()
    }
}

impl View<'_, '_> {
    fn detail(&mut self) -> AnyElement {
        let app = self.app;
        let pane = panel()
            .w(rem(340.0))
            .h_full()
            .flex_shrink_0()
            .p(rem(22.0))
            .bg(palette::mica())
            .flex()
            .flex_col();
        let Some(item) = app.selected_asset() else {
            return pane
                .child(self.empty(
                    "项目已不在列表中",
                    "刷新资源库后重新选择。",
                    Some(("关闭", Message::CloseDetail)),
                ))
                .into_any_element();
        };
        let id = strv(item, "id");
        let remote = app.is_remote();
        let size = if let Some(local) = app.selected_local_asset() {
            match app.asset_sizes.get(strv(local, "path")) {
                Some(AssetSize::Loaded(Some(size))) => bytes(*size),
                Some(AssetSize::Loaded(None)) => "—".into(),
                _ => "…".into(),
            }
        } else {
            item["size"]
                .as_u64()
                .or_else(|| item["size"].as_str()?.parse().ok())
                .filter(|size| *size > 0)
                .map(bytes)
                .unwrap_or_else(|| "—".into())
        };
        let mut body = column(18.0)
            .child(
                row(8.0)
                    .child(
                        muted(if remote {
                            "创意工坊详情"
                        } else {
                            "壁纸详情"
                        })
                        .flex_1(),
                    )
                    .child(self.icon_button(
                        "close-detail",
                        Icon::X,
                        "关闭详情",
                        Some(Message::CloseDetail),
                    )),
            )
            .child(preview(app, item, 172.0, false))
            .child(text(app.local_title(item), 19.0))
            .child(
                row(9.0)
                    .child(badge(format!(
                        "{} · {size}",
                        kind_label(strv(item, "kind"))
                    )))
                    .child(space())
                    .child(muted(if remote {
                        "STEAM WORKSHOP"
                    } else {
                        "本地项目"
                    })),
            );

        let deleting = app.active_command.as_ref().is_some_and(|(method, params)| {
            *method == "trash_wallpaper" && params["asset_id"] == id
        });
        if deleting || app.delete_confirmation.as_deref() == Some(id) {
            let workshop = crate::engine::workshop_id(Path::new(strv(item, "path"))).is_some();
            body = body
                .child(text(if deleting { "正在删除…" } else { "删除这张壁纸？" }, 17.0))
                .child(muted(if workshop {
                    "项目目录将移到系统回收站，并取消 Steam 订阅。正在播放这张壁纸的显示器会停止播放。"
                } else {
                    "壁纸文件或项目目录将移到系统回收站。正在播放这张壁纸的显示器会停止播放。"
                }))
                .child(text(strv(item, "path").to_owned(), 12.0))
                .when(!deleting, |body| body.child(row(10.0)
                    .child(self.action("cancel-trash", "取消", Message::CancelDeleteWallpaper))
                    .child(self.button("confirm-trash", (!app.busy).then_some(Message::ConfirmDeleteWallpaper)).danger().label("确认删除"))));
        } else if remote {
            body = body.child(self.workshop_detail(item));
        } else {
            body = body.child(self.local_detail(item));
        }
        pane.child(
            scroll("wallpaper-detail", self.detail_scroll)
                .child(body)
                .vertical_scrollbar(self.detail_scroll),
        )
        .into_any_element()
    }

    fn workshop_detail(&mut self, item: &Value) -> Div {
        let app = self.app;
        let id = strv(item, "id");
        let subscribed = item["subscribed"] == true;
        let favorite = item["steam_favorite"] == true;
        let downloaded = item["downloaded"] == true;
        let mut body = column(14.0).child(
            row(8.0)
                .child(badge(if downloaded { "已下载" } else { "未下载" }))
                .child(badge(if subscribed { "已订阅" } else { "未订阅" }))
                .when(item["needs_update"] == true, |row| {
                    row.child(badge("有可用更新"))
                }),
        );
        if downloaded {
            if let Some(local) = app.selected_local_asset() {
                body = body.child(
                    self.primary(
                        "open-local",
                        "打开本地壁纸并应用",
                        Message::Select(strv(local, "id").into()),
                        true,
                    )
                    .w_full(),
                );
            } else {
                body = body.child(self.action(
                    "refresh-local",
                    "刷新本地资源库",
                    Message::RefreshLibrary,
                ));
            }
        }
        let description = item["description"]
            .as_str()
            .filter(|value| !value.is_empty())
            .unwrap_or("该作品暂无描述。作者提供的项目属性将在下载后显示。");
        body.child(
            self.primary(
                "subscribe",
                if subscribed {
                    "取消 Steam 订阅"
                } else {
                    "订阅到 Steam"
                },
                Message::Service(json!({"action":"subscribe","id":id,"value":!subscribed})),
                !app.service_busy && app.service["account"]["logged_in"] == true,
            )
            .w_full(),
        )
        .child(
            row(8.0)
                .child(
                    self.primary(
                        "enqueue",
                        "下载 / 更新",
                        Message::Service(
                            json!({"action":"enqueue","id":id,"title":app.local_title(item)}),
                        ),
                        !app.service_busy,
                    )
                    .flex_1(),
                )
                .child(self.action(
                    "workshop-favorite",
                    if favorite {
                        "已在 Steam 收藏"
                    } else {
                        "Steam 收藏"
                    },
                    Message::Service(json!({"action":"favorite","id":id,"value":!favorite})),
                )),
        )
        .child(
            self.action(
                "workshop-open",
                "在 Steam 中查看",
                Message::Open(format!("steam://url/CommunityFilePage/{id}")),
            )
            .w_full(),
        )
        .child(muted(description.to_owned()))
    }

    fn local_detail(&mut self, item: &Value) -> Div {
        let app = self.app;
        let id = strv(item, "id");
        let blocked = matches!(strv(item, "kind"), "we_application" | "application")
            && app.state["backends"]["application"]["available"] != true;
        let mut body = column(18.0);
        if let Some(error) = item["error"]["message"].as_str() {
            body = body.child(text(format!("兼容提示：{error}"), 12.0).text_color(rgb(0xe7b56f)));
        }
        if blocked {
            body = body
                .child(
                    text(
                        app.state["backends"]["application"]["reason"]
                            .as_str()
                            .unwrap_or("需要启用应用兼容后端。")
                            .to_owned(),
                        12.0,
                    )
                    .text_color(rgb(0xe7b56f)),
                )
                .child(self.action(
                    "compat-settings",
                    "打开兼容设置",
                    Message::Navigate(Page::Settings),
                ));
        }
        let apply = self
            .primary(
                "apply-wallpaper",
                if app.busy {
                    "正在应用…"
                } else {
                    "应用壁纸"
                },
                Message::Apply,
                !app.busy
                    && item["error"].is_null()
                    && !blocked
                    && app.state["outputs"]
                        .as_object()
                        .is_some_and(|outputs| !outputs.is_empty()),
            )
            .w_full()
            .justify_start()
            .h(rem(40.0));
        let favorite = app.favorite(id);
        body = body
            .child(
                column(9.0)
                    .child(muted("应用到"))
                    .child(self.output("detail-output")),
            )
            .child(
                row(10.0)
                    .child(muted("缩放方式"))
                    .child(space())
                    .child(
                        self.dropdown("fit", &app.fit, ["填充", "适应", "拉伸"], |fit| {
                            Message::Fit(fit.into())
                        }),
                    ),
            )
            .child(apply)
            .child(
                row(8.0)
                    .child(
                        self.icon_button(
                            "favorite",
                            Icon::Star,
                            if favorite {
                                "取消本地收藏"
                            } else {
                                "本地收藏"
                            },
                            Some(Message::Favorite),
                        )
                        .selected(favorite),
                    )
                    .child(self.icon_button(
                        "locate",
                        Icon::FolderOpen,
                        "定位文件",
                        Some(Message::Open(strv(item, "path").into())),
                    ))
                    .child(space())
                    .child(self.icon_button(
                        "trash",
                        Icon::Trash,
                        "删除壁纸",
                        (!app.busy && !app.loading).then_some(Message::DeleteWallpaper),
                    )),
            );
        if let Some(workshop_id) = crate::engine::workshop_id(Path::new(strv(item, "path"))) {
            body = body.child(
                self.action(
                    "local-steam",
                    "查看 Steam 页面",
                    Message::Open(format!("steam://url/CommunityFilePage/{workshop_id}")),
                )
                .w_full()
                .justify_start(),
            );
        }
        if let Some(lists) = app.library["playlists"]
            .as_object()
            .filter(|lists| !lists.is_empty())
        {
            let menu = choice(
                "add-playlist-select",
                strv(&app.library["playlists"][&app.playlist], "name"),
                lists.iter().map(|(id, list)| {
                    (
                        strv(list, "name").into(),
                        Message::PlaylistSelect(id.clone()),
                    )
                }),
                self.cx,
            );
            body = body.child(rule()).child(muted("加入播放列表")).child(
                row(6.0)
                    .child(div().flex_1().child(menu))
                    .child(self.icon_button(
                        "playlist-add",
                        Icon::Plus,
                        "加入播放列表",
                        Some(Message::PlaylistAdd),
                    )),
            );
            if array(&app.library["playlists"][&app.playlist]["members"])
                .iter()
                .any(|member| member == id)
            {
                body = body.child(
                    self.action(
                        "playlist-save-properties",
                        "将当前属性保存到此列表",
                        Message::PlaylistSaveProperties,
                    )
                    .w_full(),
                );
            }
        }
        let definitions = array(&app.properties["definitions"]);
        let editable = app.can_edit_properties();
        body = body.child(rule()).child(
            row(8.0).child(text("项目属性", 17.0).flex_1()).child(
                self.button(
                    "reset-properties",
                    (!app.busy && editable && !definitions.is_empty())
                        .then_some(Message::ResetProperties),
                )
                .ghost()
                .label("重置"),
            ),
        );
        if definitions.is_empty() {
            return body.child(muted(
                if id.starts_with("we:") && app.properties.is_null() {
                    "正在读取项目属性…"
                } else {
                    "这个项目没有可编辑的属性。音量和播放控制在窗口底部。"
                },
            ));
        }
        body = body.child(muted(if editable {
            "修改会自动保存，支持的项目即时生效。"
        } else {
            "请先将此壁纸应用到所选显示器，再调整实时属性。"
        }));
        for definition in definitions {
            if app.prop_state()["visible"][strv(definition, "key")] != false {
                body = body.child(self.property(definition, id));
            }
        }
        let save_enabled = !app.busy && !app.preset_name.trim().is_empty();
        body = body.child(rule()).child(text("属性预设", 17.0)).child(
            row(6.0)
                .child(div().flex_1().child(self.input(
                    "preset-name",
                    "预设名称",
                    &app.preset_name,
                    Message::PresetName,
                    save_enabled.then_some(Message::SavePreset),
                )))
                .child(self.primary("save-preset", "保存", Message::SavePreset, save_enabled)),
        );
        if let Some(presets) = app.properties["presets"].as_object() {
            for name in presets.keys() {
                body = body.child(
                    row(6.0)
                        .child(
                            self.button(
                                &format!("preset-{name}"),
                                editable.then(|| Message::LoadPreset(name.clone())),
                            )
                            .label(name.clone())
                            .flex_1(),
                        )
                        .child(
                            self.action(
                                &format!("delete-preset-{name}"),
                                "删除",
                                Message::DeletePreset(name.clone()),
                            )
                            .ghost(),
                        ),
                );
            }
        }
        body
    }

    fn property(&mut self, def: &Value, asset: &str) -> AnyElement {
        let app = self.app;
        let key = strv(def, "key");
        let kind = strv(def, "type");
        let locale = &app.properties["localization"];
        let label = property_label(locale, def["text"].as_str().unwrap_or(key));
        let value = app.property_value(key);
        let field = format!("property-{asset}-{key}");
        if kind == "group" {
            return text(label, 14.0).pt(rem(12.0)).into_any_element();
        }
        if kind == "text" {
            return muted(truncate(&label, 160)).into_any_element();
        }
        if def["editable"] != true {
            return column(4.0)
                .child(muted(label))
                .child(muted(
                    def["error"]
                        .as_str()
                        .unwrap_or("暂不支持此属性，原始定义会保留。")
                        .to_owned(),
                ))
                .into_any_element();
        }
        if kind == "color" {
            return self.color_property(key, label, &value);
        }
        let choices = || {
            array(&def["options"]).iter().map(|option| {
                let label = option["label"]
                    .as_str()
                    .or_else(|| option["value"].as_str())
                    .unwrap_or("选项");
                (property_label(locale, label), &option["value"])
            })
        };
        let selected = || {
            choices()
                .find(|(_, option)| **option == value)
                .map(|(label, _)| label)
                .unwrap_or_else(|| "未选择".into())
        };
        if !app.can_edit_properties() {
            let display = match kind {
                "combo" => selected(),
                "bool" => if value == true {
                    "已开启"
                } else {
                    "已关闭"
                }
                .into(),
                _ => value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string()),
            };
            return column(6.0)
                .child(muted(label))
                .child(muted(truncate(&display, 60)))
                .into_any_element();
        }
        let message_key = key.to_owned();
        if kind == "bool" {
            return self
                .check(&field, label, value == true, move |checked| {
                    Message::Property(message_key.clone(), json!(checked))
                })
                .into_any_element();
        }
        let editor = match kind {
            "slider" => {
                let min = def["min"].as_f64().unwrap_or(0.0) as f32;
                let max = def["max"].as_f64().unwrap_or(100.0) as f32;
                let current = value.as_f64().unwrap_or(f64::from(min)) as f32;
                let step =
                    def["step"]
                        .as_f64()
                        .unwrap_or(if def["fraction"] == true { 0.01 } else { 1.0 })
                        as f32;
                let slider = self.controls.slider(
                    &field,
                    SliderState::new()
                        .min(min)
                        .max(max)
                        .step(step.max(0.0001))
                        .default_value(current),
                    move |value| Message::Property(message_key.clone(), json!(value)),
                    self.window,
                    self.cx,
                );
                row(10.0)
                    .child(
                        div()
                            .flex_1()
                            .child(slider.accessibility_label(label.clone())),
                    )
                    .child(muted(format!("{current:.2}")))
                    .into_any_element()
            }
            "combo" => choice(
                &field,
                &selected(),
                choices()
                    .map(|(label, option)| (label, Message::Property(key.into(), option.clone()))),
                self.cx,
            ),
            _ => {
                let draft = app.drafts.get(key).map(String::as_str).unwrap_or("");
                let commit = Message::CommitProperty(key.into());
                let (label, action) = match kind {
                    "directory" | "file" => (
                        "选择",
                        Message::PickProperty(key.into(), kind == "directory"),
                    ),
                    _ => ("保存", commit.clone()),
                };
                row(6.0)
                    .child(div().flex_1().min_w_0().child(self.input(
                        &field,
                        "",
                        draft,
                        move |value| Message::PropertyText(message_key.clone(), value),
                        Some(commit),
                    )))
                    .child(self.action(&format!("{field}-save"), label, action))
                    .into_any_element()
            }
        };
        column(8.0)
            .child(text(label, 12.0))
            .child(editor)
            .into_any_element()
    }

    fn color_property(&mut self, key: &str, label: String, value: &Value) -> AnyElement {
        let app = self.app;
        let button = self
            .button(
                &format!("color-swatch-{key}"),
                app.can_edit_properties()
                    .then(|| Message::EditColor(key.into())),
            )
            .w_full()
            .h(rem(44.0))
            .child(
                row(8.0).w_full().child(text(label, 13.0).flex_1()).child(
                    div()
                        .size(rem(24.0))
                        .rounded_full()
                        .bg(color_picker::color(value))
                        .border_1()
                        .border_color(rgba(0xffffff40)),
                ),
            );
        let field = div().relative().child(button);
        let Some(editor) = app.color_editor.as_ref().filter(|editor| editor.key == key) else {
            return field.into_any_element();
        };
        let [hue, saturation, value] = editor.hsv;
        let color = |hsv| {
            let [r, g, b] = color_picker::rgb(hsv);
            gpui::Rgba { r, g, b, a: 1.0 }
        };
        let bounds = std::rc::Rc::new(std::cell::Cell::<gpui::Bounds<gpui::Pixels>>::default());
        let measure = bounds.clone();
        let click = bounds.clone();
        let focus = self.controls.focus_handle("color-field", self.cx);
        let brightness = palette::gradient(180.0, rgba(0x00000000), gpui::black());
        let plane = div()
            .id("color-field")
            .track_focus(&focus)
            .tab_index(0)
            .relative()
            .w_full()
            .h(rem(140.0))
            .overflow_hidden()
            .rounded(rem(8.0))
            .cursor_crosshair()
            .border_1()
            .border_color(rgba(palette::LINE))
            .focus(|plane| plane.border_color(app.accent))
            .bg(palette::gradient(
                90.0,
                gpui::white(),
                color([hue, 1.0, 1.0]),
            ))
            .child(div().absolute().inset_0().bg(brightness))
            .child(
                div()
                    .absolute()
                    .size(rem(10.0))
                    .rounded_full()
                    .border_2()
                    .border_color(gpui::white())
                    .left(relative(saturation))
                    .top(relative(1.0 - value)),
            )
            .child(
                canvas(move |bounds, _, _| measure.set(bounds), |_, (), _, _| {})
                    .absolute()
                    .inset_0()
                    .size_full(),
            )
            .on_mouse_down(
                gpui::MouseButton::Left,
                self.cx
                    .listener(move |desktop, event: &gpui::MouseDownEvent, window, cx| {
                        window.focus(&focus, cx);
                        set_color_at(desktop, click.get(), event.position, window, cx);
                    }),
            )
            .on_mouse_move(self.cx.listener(
                move |desktop, event: &gpui::MouseMoveEvent, window, cx| {
                    if event.pressed_button == Some(gpui::MouseButton::Left) {
                        set_color_at(desktop, bounds.get(), event.position, window, cx);
                    }
                },
            ))
            .on_key_down(
                self.cx
                    .listener(|desktop, event: &gpui::KeyDownEvent, window, cx| {
                        let Some(editor) = desktop.model.color_editor.as_ref() else {
                            return;
                        };
                        let mut hsv = editor.hsv;
                        match event.keystroke.key.as_str() {
                            "left" => hsv[1] -= 0.02,
                            "right" => hsv[1] += 0.02,
                            "up" => hsv[2] += 0.02,
                            "down" => hsv[2] -= 0.02,
                            _ => return,
                        }
                        desktop.dispatch(Message::ColorChanged(hsv), window, cx);
                        cx.stop_propagation();
                    }),
            );
        let slider = self
            .controls
            .slider(
                "color-hue",
                SliderState::new().max(1.0).step(0.01).default_value(hue),
                Message::ColorHue,
                self.window,
                self.cx,
            )
            .accessibility_label("色相");
        let popup = card()
            .id("color-editor")
            .w(rem(254.0))
            .p(rem(12.0))
            .shadow_lg()
            .on_mouse_down_out(self.cx.listener(|desktop, _, window, cx| {
                desktop.dispatch(Message::CloseColor, window, cx);
            }))
            .child(
                column(10.0)
                    .child(plane)
                    .child(
                        row(8.0)
                            .child(muted("色相"))
                            .child(div().flex_1().child(slider)),
                    )
                    .child(
                        row(8.0)
                            .child(space())
                            .child(self.action("cancel-color", "取消", Message::CloseColor))
                            .child(self.primary("save-color", "保存", Message::SaveColor, true)),
                    ),
            );
        field
            .child(
                div().absolute().right_0().top_full().size_0().child(
                    gpui::deferred(
                        gpui::anchored()
                            .anchor(gpui::Anchor::TopRight)
                            .snap_to_window_with_margin(gpui::px(8.0))
                            .child(popup),
                    )
                    .with_priority(1),
                ),
            )
            .into_any_element()
    }
}

fn set_color_at(
    desktop: &mut Desktop,
    bounds: gpui::Bounds<gpui::Pixels>,
    position: gpui::Point<gpui::Pixels>,
    window: &mut Window,
    cx: &mut Context<Desktop>,
) {
    if let Some(editor) = desktop.model.color_editor.as_ref() {
        let point = position - bounds.origin;
        let saturation = f32::from(point.x) / f32::from(bounds.size.width);
        let value = 1.0 - f32::from(point.y) / f32::from(bounds.size.height);
        desktop.dispatch(
            Message::ColorChanged([editor.hsv[0], saturation, value]),
            window,
            cx,
        );
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        format!("{}…", s.chars().take(n).collect::<String>())
    } else {
        s.into()
    }
}

fn property_label(localization: &Value, key: &str) -> String {
    for language in [
        "zh-chs", "zh-cn", "zh-CN", "schinese", "en-us", "en-US", "english",
    ] {
        if let Some(label) = localization[language][key]
            .as_str()
            .filter(|label| !label.trim().is_empty() && *label != key)
        {
            return plain_label(label);
        }
    }
    plain_label(key)
}
fn plain_label(s: &str) -> String {
    if let Some(label) = match s {
        "ui_browse_properties_scheme_color" => Some("配色"),
        "ui_browse_properties_audio_volume" => Some("音量"),
        "ui_browse_properties_playbackrate" => Some("播放速度"),
        "ui_boot" => Some("启动时播放开场动画"),
        "ui_language" => Some("界面语言"),
        "ui_language_0" => Some("简体中文"),
        "ui_language_1" => Some("English"),
        "ui_desktopmode" => Some("桌面模式"),
        _ => None,
    } {
        return label.into();
    }

    let mut result = String::new();
    let mut tag = false;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' => tag = false,
            _ if !tag => result.push(c),
            _ => {}
        }
    }
    let result = result
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .trim()
        .to_owned();
    if let Some(key) = result.strip_prefix("ui_") {
        if let Some(index) = key
            .rsplit('_')
            .next()
            .and_then(|index| index.parse::<usize>().ok())
        {
            return format!("选项 {}", index.saturating_add(1));
        }
        return "自定义设置".into();
    }
    // Many projects author bilingual headings. Keep the Chinese side compact.
    if let Some((chinese, _)) = result.split_once(" | ")
        && chinese
            .chars()
            .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
    {
        return chinese.trim().to_owned();
    }
    result
}

fn bytes(v: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];
    let mut value = v as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < units.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{v} B")
    } else {
        format!("{value:.1} {}", units[unit])
    }
}

impl View<'_, '_> {
    fn playback(&mut self) -> Div {
        let app = self.app;
        let targets = app.playback_targets();
        let output = app.current_output();
        let mixed = app.playback_mixed();
        let current = strv(output, "current");
        let item = app
            .catalog
            .iter()
            .find(|item| !mixed && strv(item, "id") == current);
        let title = if mixed {
            "多显示器 · 状态不同".into()
        } else {
            item.map(|item| app.local_title(item)).unwrap_or_else(|| {
                if current.is_empty() {
                    "桌面已就绪".into()
                } else {
                    "当前壁纸".into()
                }
            })
        };
        let has_current = targets.iter().any(|name| {
            app.state["outputs"][name]["current"]
                .as_str()
                .is_some_and(|id| !id.is_empty())
        });
        let paused = targets
            .iter()
            .all(|name| app.state["outputs"][name]["paused"] == true);
        let muted_all = targets
            .iter()
            .all(|name| app.state["outputs"][name]["mute"] == true);
        let output_name = targets.first().map(String::as_str).unwrap_or("");
        let settings = app.playback_settings(output_name);
        let members = app.playback_members(output_name);
        let source = app.playback_source();
        let source_title = match source {
            "library" => "资源库",
            "favorites" => "收藏",
            "single" => "单张壁纸",
            id => app.library["playlists"][id]["name"]
                .as_str()
                .unwrap_or("单张壁纸"),
        };
        let mut summary = if mixed {
            "点击查看各显示器".into()
        } else if current.is_empty() {
            "选择一张壁纸开始".into()
        } else {
            source_title.to_owned()
        };
        if !mixed && !current.is_empty() {
            if let Some(index) = members.iter().position(|id| id == current) {
                summary.push_str(&format!(" · {}/{}", index + 1, members.len()));
            }
            if settings["enabled"] == true {
                summary.push_str(" · 自动轮换");
            }
            if output["effective_paused"] == true || paused {
                for reason in array(&output["pause_reasons"])
                    .iter()
                    .filter_map(Value::as_str)
                {
                    summary.push_str(" · ");
                    summary.push_str(match reason {
                        "session_locked" => "锁屏时暂停",
                        "sleep" => "休眠时暂停",
                        "session_inactive" => "会话不活跃",
                        "fullscreen" => "全屏应用时暂停",
                        "battery" => "电池供电时暂停",
                        "user" => "手动暂停",
                        "playback_error" => "播放遇到错误",
                        _ => "性能策略暂停",
                    });
                }
            }
        }
        let info = row(12.0)
            .flex_1()
            .min_w_0()
            .when_some(item, |info, item| {
                info.child(
                    div()
                        .w(rem(60.0))
                        .flex_shrink_0()
                        .child(preview(app, item, 40.0, true)),
                )
            })
            .child(
                column(1.0)
                    .flex_1()
                    .min_w_0()
                    .child(text(title, 13.0).truncate())
                    .child(
                        self.button(
                            "show-playback-source",
                            Some(if mixed {
                                Message::ToggleQueue
                            } else {
                                Message::ShowPlaybackSource
                            }),
                        )
                        .text()
                        .compact()
                        .justify_start()
                        .child(muted(summary).w_full().text_size(rem(11.0)).truncate()),
                    ),
            );
        let can_step = !app.busy
            && targets.iter().any(|name| {
                app.state["outputs"][name]["current"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty())
                    && !app.playback_members(name).is_empty()
            });
        let can_previous = can_step
            && targets
                .iter()
                .any(|name| app.state["rotations"][name]["can_previous"] != false);
        let compact = self.content_width() < 820.0;
        let mut controls = row(if compact { 4.0 } else { 8.0 })
            .child(self.icon_button(
                "previous-wallpaper",
                Icon::ChevronLeft,
                "上一张",
                can_previous.then_some(Message::Previous),
            ))
            .child(
                self.icon_button(
                    "playback-toggle",
                    if paused { Icon::Play } else { Icon::Pause },
                    if paused { "继续播放" } else { "暂停" },
                    (has_current && !app.busy)
                        .then_some(Message::Playback(json!({"paused":!paused}))),
                )
                .primary(),
            )
            .child(self.icon_button(
                "next-wallpaper",
                Icon::SkipForward,
                "下一张",
                can_step.then_some(Message::Next),
            ))
            .child(
                self.icon_button(
                    "toggle-queue",
                    Icon::ListMusic,
                    "当前播放队列与轮换设置",
                    Some(Message::ToggleQueue),
                )
                .selected(app.queue_open),
            );
        if can_step && !mixed {
            let mode = if settings["mode"] == "random" {
                "随机挑选"
            } else {
                "顺序切换"
            };
            controls = controls.child(self.dropdown(
                "playback-mode",
                mode,
                ["顺序切换", "随机挑选"],
                |mode| Message::PlaybackMode(mode.into()),
            ));
        }
        let audio_available = strv(output, "backend") != "application";
        controls = controls.child(
            self.icon_button(
                "mute",
                if muted_all {
                    Icon::VolumeX
                } else {
                    Icon::Volume2
                },
                if muted_all { "取消静音" } else { "静音" },
                (has_current && audio_available)
                    .then_some(Message::Playback(json!({"mute":!muted_all}))),
            ),
        );
        if audio_available && !current.is_empty() && !mixed && !compact {
            controls = controls.child(div().w(rem(84.0)).child(self.volume("bar-volume")));
        }
        let output_picker = div()
            .w(rem(if compact { 126.0 } else { 136.0 }))
            .child(self.output("bar-output"));
        let contents = if compact {
            column(10.0)
                .child(row(10.0).child(info).child(output_picker))
                .child(controls)
        } else {
            row(14.0).child(info).child(controls).child(output_picker)
        };
        let bar = panel()
            .relative()
            .w_full()
            .rounded(rem(24.0))
            .overflow_hidden()
            .shadow_lg()
            .bg(rgb(palette::PANEL))
            .when_some(app.ambient.clone(), |bar, image| {
                bar.child(
                    img(image)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .rounded(rem(24.0))
                        .object_fit(ObjectFit::Fill),
                )
            })
            .child(
                div()
                    .relative()
                    .bg(palette::glass())
                    .rounded(rem(24.0))
                    .px(rem(14.0))
                    .py(rem(10.0))
                    .child(contents),
            );
        column(8.0)
            .w_full()
            .max_w(rem(960.0))
            .when(app.queue_open, |layout| {
                layout.child(
                    div()
                        .flex()
                        .justify_end()
                        .child(fade(self.queue(), "queue-entrance")),
                )
            })
            .child(bar)
    }

    fn content_width(&self) -> f32 {
        let app = self.app;
        let sidebar = if app.filters_open
            && matches!(app.page, Page::Library | Page::Discover | Page::Workshop)
        {
            260.0
        } else if app.sidebar_collapsed {
            60.0
        } else {
            200.0
        };
        let detail = if app.selected.is_some()
            && matches!(
                app.page,
                Page::Library | Page::Discover | Page::Workshop | Page::Playlists
            ) {
            350.0
        } else {
            0.0
        };
        f32::from(self.window.viewport_size().width) * 100.0 / f32::from(app.ui_scale)
            - 70.0
            - sidebar
            - detail
    }

    fn volume(&mut self, id: &str) -> gpui_component::slider::Slider {
        self.controls
            .slider(
                id,
                SliderState::new().max(100.0).step(1.0).default_value(
                    self.app.current_output()["volume"].as_u64().unwrap_or(100) as f32,
                ),
                |value| Message::Playback(json!({"volume":value.round() as u32})),
                self.window,
                self.cx,
            )
            .accessibility_label("音量")
    }

    fn queue(&mut self) -> Div {
        let app = self.app;
        let targets = app.playback_targets();
        let mut content =
            column(12.0).child(row(8.0).child(text("当前播放范围", 17.0).flex_1()).child(
                self.icon_button(
                    "close-queue",
                    Icon::X,
                    "关闭播放队列",
                    Some(Message::ToggleQueue),
                ),
            ));
        let popup = panel()
            .w_full()
            .max_w(rem(520.0))
            .bg(rgb(palette::PANEL))
            .shadow_lg()
            .p(rem(18.0));
        if app.playback_mixed() {
            let mut list = column(8.0);
            for name in targets {
                let current = strv(&app.state["outputs"][&name], "current");
                let title = app
                    .catalog
                    .iter()
                    .find(|item| strv(item, "id") == current)
                    .map(|item| app.local_title(item))
                    .unwrap_or_else(|| "未播放".into());
                let id = format!("queue-output-{name}");
                list = list.child(
                    self.action(&id, format!("{name} · {title}"), Message::Output(name))
                        .w_full(),
                );
            }
            return popup.child(
                content
                    .child(muted("选择显示器以查看它的播放范围与设置"))
                    .child(
                        div().h(rem(180.0)).flex().flex_col().child(
                            scroll("queue-outputs", self.queue_scroll)
                                .child(list)
                                .vertical_scrollbar(self.queue_scroll),
                        ),
                    ),
            );
        }
        let name = targets.first().map(String::as_str).unwrap_or("");
        let settings = app.playback_settings(name);
        let source = app.playback_source();
        let members = app.playback_members(name);
        let current = strv(app.current_output(), "current");
        let mut list = column(4.0);
        for (index, id) in members.iter().enumerate() {
            let title = app
                .catalog
                .iter()
                .find(|item| strv(item, "id") == id)
                .map(|item| app.local_title(item))
                .unwrap_or_else(|| id.clone());
            let active = id == current;
            list = list.child(
                self.button(
                    &format!("queue-{index}"),
                    (!app.busy).then(|| Message::PlayQueued(id.clone())),
                )
                .ghost()
                .selected(active)
                .w_full()
                .justify_start()
                .child(
                    row(10.0)
                        .w_full()
                        .child(
                            icon(if app.current_output()["paused"] == true {
                                Icon::Pause
                            } else {
                                Icon::Play
                            })
                            .opacity(if active { 1.0 } else { 0.0 }),
                        )
                        .child(muted(format!("{:02}", index + 1)))
                        .child(text(title, 13.0).truncate()),
                ),
            );
        }
        if members.is_empty() {
            list = list.child(muted("当前为单张壁纸，可加入播放列表后继续切换。"));
        }
        content = content.child(
            div().h(rem(180.0)).flex().flex_col().child(
                scroll("queue-members", self.queue_scroll)
                    .child(list)
                    .vertical_scrollbar(self.queue_scroll),
            ),
        );
        if !members.is_empty() {
            let minutes = settings["interval_seconds"].as_u64().unwrap_or(1800) / 60;
            let mut intervals = vec![1, 5, 15, 30, 60, 120];
            if !intervals.contains(&minutes) {
                intervals.push(minutes);
                intervals.sort_unstable();
            }
            content = content.child(
                row(8.0)
                    .child(self.check(
                        "auto-rotation",
                        "自动轮换",
                        settings["enabled"] == true,
                        Message::AutoRotation,
                    ))
                    .child(space())
                    .child(muted("每隔"))
                    .child(self.dropdown(
                        "auto-rotation-interval",
                        &minutes.to_string(),
                        intervals,
                        Message::PlaybackInterval,
                    ))
                    .child(muted("分钟")),
            );
        }
        if !current.is_empty() && strv(app.current_output(), "backend") != "application" {
            content = content.child(
                row(12.0)
                    .child(muted("音量"))
                    .child(div().flex_1().child(self.volume("queue-volume"))),
            );
        }
        popup.child(
            content.child(
                row(8.0)
                    .child(self.action(
                        "manage-playback-source",
                        if app.library["playlists"][source].is_object() {
                            "管理列表"
                        } else {
                            "查看资源库"
                        },
                        Message::ShowPlaybackSource,
                    ))
                    .child(space())
                    .child(self.icon_button(
                        "stop",
                        Icon::Square,
                        "停止播放",
                        (!current.is_empty() && !app.busy).then_some(Message::Stop),
                    )),
            ),
        )
    }

    fn page(&self, id: &'static str, content: Div) -> AnyElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .px(rem(32.0))
            .pt(rem(28.0))
            .child(
                scroll(id, self.page_scroll)
                    .child(content.pb(rem(GRID_BOTTOM)))
                    .vertical_scrollbar(self.page_scroll),
            )
            .into_any_element()
    }

    fn downloads(&mut self) -> AnyElement {
        let app = self.app;
        let mut content = column(15.0).child(text("下载", 28.0));
        if let Some(error) = app.service["account"]["error"].as_str() {
            content = content
                .child(text(error.to_owned(), 13.0).text_color(rgb(0xe7b56f)))
                .child(self.action(
                    "downloads-steam",
                    "打开 Steam",
                    Message::Open("steam://open/main".into()),
                ));
        }
        let jobs = array(&app.service["jobs"]);
        if app.service.is_null() && app.service_polling {
            content = content.child(muted("正在读取下载队列…"));
        } else if jobs.is_empty() {
            content = content.child(self.empty(
                "下载队列很安静",
                "在创意工坊选择喜欢的作品，点击「下载 / 更新」。",
                Some(("浏览创意工坊", Message::Navigate(Page::Workshop))),
            ));
        } else {
            let can_pause = !app.service_busy
                && jobs.iter().any(|job| {
                    matches!(strv(job, "status"), "queued" | "downloading" | "updating")
                });
            let can_resume = !app.service_busy && jobs.iter().any(|job| job["status"] == "paused");
            content = content.child(
                row(8.0)
                    .child(self.icon_button(
                        "download-pause-all",
                        Icon::Pause,
                        "暂停全部下载",
                        can_pause.then_some(Message::Service(json!({"action":"pause"}))),
                    ))
                    .child(self.icon_button(
                        "download-resume-all",
                        Icon::Play,
                        "恢复全部下载",
                        can_resume.then_some(Message::Service(json!({"action":"resume"}))),
                    ))
                    .child(self.action(
                        "download-manage",
                        "在 Steam 管理",
                        Message::Open("steam://nav/downloads".into()),
                    )),
            );
        }
        for job in jobs {
            let id = strv(job, "id");
            let downloaded = job["downloaded"].as_u64().unwrap_or(0);
            let total = job["total"].as_u64().unwrap_or(0);
            let progress = if total > 0 {
                (downloaded as f32 / total as f32).min(1.0)
            } else {
                0.0
            };
            let status = strv(job, "status");
            let label = match status {
                "queued" => "等待中",
                "downloading" => "下载中",
                "updating" => "正在更新",
                "paused" => "已暂停",
                "completed" | "installed" => "已完成",
                "cancelled" => "已移出队列",
                "failed" | "error" => "需要重试",
                "update_required" | "update_available" => "有更新",
                _ => status,
            };
            let title = job["title"]
                .as_str()
                .filter(|title| !title.is_empty())
                .unwrap_or(id);
            content = content.child(
                card().p(rem(22.0)).child(
                    column(15.0)
                        .child(
                            row(8.0)
                                .child(text(title.to_owned(), 17.0).flex_1())
                                .child(badge(label.to_owned())),
                        )
                        .child(
                            div().h(rem(5.0)).rounded_full().bg(rgba(0x717c9240)).child(
                                div()
                                    .h_full()
                                    .w(relative(progress))
                                    .rounded_full()
                                    .bg(app.accent),
                            ),
                        )
                        .child(
                            row(8.0)
                                .child(
                                    muted(format!(
                                        "{} / {}",
                                        bytes(downloaded),
                                        if total > 0 {
                                            bytes(total)
                                        } else {
                                            "等待 Steam 提供大小".into()
                                        }
                                    ))
                                    .flex_1(),
                                )
                                .child(
                                    self.icon_button(
                                        &format!("retry-{id}"),
                                        Icon::RefreshCw,
                                        if status == "update_available" {
                                            "更新"
                                        } else {
                                            "重试"
                                        },
                                        (!app.service_busy
                                            && matches!(
                                                status,
                                                "error"
                                                    | "failed"
                                                    | "cancelled"
                                                    | "update_available"
                                            ))
                                        .then_some(
                                            Message::Service(json!({"action":"retry","id":id})),
                                        ),
                                    ),
                                )
                                .child(self.icon_button(
                                    &format!("cancel-download-{id}"),
                                    Icon::X,
                                    "取消排队",
                                    (!app.service_busy && status == "queued").then_some(
                                        Message::Service(json!({"action":"cancel","id":id})),
                                    ),
                                )),
                        )
                        .when_some(
                            job["error"].as_str().filter(|error| !error.is_empty()),
                            |card, error| {
                                card.child(text(error.to_owned(), 12.0).text_color(rgb(0xf0a98f)))
                            },
                        ),
                ),
            );
        }
        self.page("downloads", content)
    }
}

impl View<'_, '_> {
    fn playlists(&mut self) -> AnyElement {
        let app = self.app;
        let can_save = !app.playlist_name.trim().is_empty() && !app.busy;
        let header = row(10.0)
            .child(div().flex_1().child(self.input(
                "playlist-name",
                "输入播放列表名称",
                &app.playlist_name,
                Message::PlaylistName,
                None,
            )))
            .child(self.primary(
                "create-playlist",
                "新建列表",
                Message::CreatePlaylist,
                can_save,
            ));
        let mut content = column(18.0).child(text("播放列表", 28.0)).child(header);
        let Some(lists) = app.library["playlists"]
            .as_object()
            .filter(|lists| !lists.is_empty())
        else {
            content = content.child(self.empty(
                "创建你的第一份播放列表",
                "创建后，从资源库选中壁纸并加入列表。",
                None,
            ));
            return self.page("playlists", content);
        };
        let current = strv(&app.library["playlists"][&app.playlist], "name");
        let menu = choice(
            "choose-playlist",
            current,
            lists.iter().map(|(id, list)| {
                (
                    strv(list, "name").into(),
                    Message::PlaylistSelect(id.clone()),
                )
            }),
            self.cx,
        );
        let members = array(&app.library["playlists"][&app.playlist]["members"]);
        content = content
            .child(
                row(8.0)
                    .child(div().flex_1().child(menu))
                    .child(self.action("rename-playlist", "重命名", Message::RenamePlaylist))
                    .child(
                        self.button(
                            "delete-playlist",
                            (!app.busy && !app.playlist.is_empty())
                                .then_some(Message::DeletePlaylist),
                        )
                        .label("删除列表"),
                    ),
            )
            .child(div().child(self.primary(
                "start-playlist",
                "播放此列表",
                Message::PlayPlaylist(None),
                !members.is_empty() && !app.busy,
            )));
        let mut list = column(8.0);
        for (index, member) in members.iter().enumerate() {
            let id = member.as_str().unwrap_or("");
            let item = app.catalog.iter().find(|asset| strv(asset, "id") == id);
            let title = item
                .map(|item| app.local_title(item))
                .unwrap_or_else(|| format!("项目暂不可用：{id}"));
            let playing = !app.playback_mixed()
                && app.playback_source() == app.playlist
                && strv(app.current_output(), "current") == id;
            let pause = playing && app.current_output()["paused"] != true;
            let line = row(9.0)
                .child(muted(format!("{:02}", index + 1)))
                .child(self.icon_button(
                    &format!("play-list-item-{index}"),
                    if pause { Icon::Pause } else { Icon::Play },
                    if playing {
                        "正在播放此项"
                    } else {
                        "从此项播放列表"
                    },
                    (!app.busy && item.is_some()).then(|| {
                        if playing {
                            Message::Playback(json!({"paused":pause}))
                        } else {
                            Message::PlayPlaylist(Some(id.into()))
                        }
                    }),
                ))
                .when_some(item, |line, item| {
                    line.child(
                        div()
                            .w(rem(76.0))
                            .flex_shrink_0()
                            .child(preview(app, item, 48.0, true)),
                    )
                })
                .child(
                    self.action(
                        &format!("playlist-item-{index}"),
                        truncate(&title, 38),
                        Message::Select(id.into()),
                    )
                    .text()
                    .flex_1()
                    .min_w_0()
                    .justify_start(),
                )
                .child(self.icon_button(
                    &format!("move-up-{index}"),
                    Icon::ArrowUp,
                    "上移",
                    (index > 0).then_some(Message::PlaylistMove(index, -1)),
                ))
                .child(self.icon_button(
                    &format!("move-down-{index}"),
                    Icon::ArrowDown,
                    "下移",
                    (index + 1 < members.len()).then_some(Message::PlaylistMove(index, 1)),
                ))
                .child(
                    self.action(
                        &format!("remove-member-{index}"),
                        "移除",
                        Message::PlaylistRemove(index),
                    )
                    .ghost(),
                );
            list = list.child(
                card()
                    .p(rem(12.0))
                    .when(playing, |card| card.border_1().border_color(app.accent))
                    .child(line),
            );
        }
        if members.is_empty() {
            list = list.child(muted(
                "列表还是空的。去资源库选择壁纸，在详情面板加入这个列表。",
            ));
        }
        content = content.child(list);
        let rotation_active = app.playback_targets().iter().any(|name| {
            let settings = app.playback_settings(name);
            settings["source"] == app.playlist && settings["enabled"] == true
        });
        let mut rotation = column(14.0)
            .child(text("轮换规则", 17.0))
            .child(
                row(12.0)
                    .child(muted("显示器"))
                    .child(self.output("rotation-output"))
                    .child(space())
                    .child(self.check(
                        "rotation-random",
                        "随机播放",
                        app.rotation_random,
                        Message::RotationRandom,
                    )),
            )
            .child(
                row(10.0)
                    .child(muted("每隔"))
                    .child(div().w(rem(70.0)).child(self.input(
                        "rotation-interval",
                        "30",
                        &app.rotation_interval,
                        Message::RotationInterval,
                        None,
                    )))
                    .child(muted("分钟切换"))
                    .child(space())
                    .child(self.check(
                        "schedule-enabled",
                        "限制时间段",
                        app.schedule_enabled,
                        Message::ScheduleEnabled,
                    )),
            );
        if app.schedule_enabled {
            rotation = rotation.child(
                row(10.0)
                    .flex_wrap()
                    .child(muted("每天"))
                    .child(div().w(rem(90.0)).child(self.input(
                        "schedule-start",
                        "08:00",
                        &app.schedule_start,
                        Message::ScheduleStart,
                        None,
                    )))
                    .child(muted("至"))
                    .child(div().w(rem(90.0)).child(self.input(
                        "schedule-end",
                        "23:00",
                        &app.schedule_end,
                        Message::ScheduleEnd,
                        None,
                    )))
                    .child(muted("支持跨午夜；时段外保留当前壁纸")),
            );
        }
        rotation = rotation.child(
            row(8.0)
                .flex_wrap()
                .child(self.primary(
                    "enable-rotation",
                    "保存并启用自动轮换",
                    Message::StartRotation(true),
                    !members.is_empty() && !app.busy,
                ))
                .child(self.icon_button(
                    "disable-rotation",
                    Icon::Square,
                    "关闭此列表的自动轮换",
                    rotation_active.then_some(Message::StartRotation(false)),
                ))
                .child(space())
                .child(self.action(
                    "add-wallpapers",
                    "添加壁纸",
                    Message::Navigate(Page::Library),
                )),
        );
        self.page(
            "playlists",
            content.child(card().bg(rgb(palette::PANEL)).p(rem(22.0)).child(rotation)),
        )
    }

    fn displays(&mut self) -> AnyElement {
        let app = self.app;
        let mut content = column(20.0).child(text("显示器", 28.0))
            .child(muted("独立选择壁纸，或应用到全部显示器。相同视频和场景共享播放时钟；网页与应用暂不支持帧同步。"));
        if let Some(outputs) = app.state["outputs"].as_object() {
            for (name, output) in outputs {
                let display = &app.displays[name];
                let geometry = display["current_mode"]
                    .as_u64()
                    .and_then(|index| display["modes"].get(index as usize))
                    .map(|mode| format!("{} × {}", mode["width"], mode["height"]))
                    .unwrap_or_else(|| "Wayland 显示器".into());
                let scale = display["logical"]["scale"].as_f64().unwrap_or(1.0) * 100.0;
                let transform = display["logical"]["transform"].as_str().unwrap_or("正常");
                let title = app
                    .catalog
                    .iter()
                    .find(|item| item["id"] == output["current"])
                    .map(|item| app.local_title(item))
                    .unwrap_or_else(|| "尚未设置壁纸".into());
                let paused = output["paused"] == true;
                let screen = card()
                    .w(rem(200.0))
                    .h(rem(130.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        column(7.0)
                            .items_center()
                            .child(
                                icon(Icon::Monitor)
                                    .text_size(rem(34.0))
                                    .line_height(rem(36.0))
                                    .text_color(rgb(palette::MUTED)),
                            )
                            .child(text(name.clone(), 18.0))
                            .child(muted(geometry)),
                    );
                let info = column(12.0)
                    .flex_1()
                    .min_w_0()
                    .child(text(name.clone(), 17.0))
                    .child(muted(format!("缩放 {scale:.0}% · 方向 {transform}")))
                    .child(text(title, 14.0))
                    .child(
                        row(8.0)
                            .flex_wrap()
                            .child(self.action(
                                &format!("select-display-{name}"),
                                "选择此显示器",
                                Message::Output(name.clone()),
                            ))
                            .child(self.icon_button(
                                &format!("pause-display-{name}"),
                                if paused { Icon::Play } else { Icon::Pause },
                                if paused { "继续播放" } else { "暂停" },
                                Some(Message::Command(
                                    "set_playback",
                                    json!({"output":name,"paused":!paused}),
                                )),
                            ))
                            .child(self.icon_button(
                                &format!("stop-display-{name}"),
                                Icon::Square,
                                "停止",
                                Some(Message::Command("release", json!({"output":name}))),
                            )),
                    )
                    .when_some(output["error"]["message"].as_str(), |info, error| {
                        info.child(text(error.to_owned(), 12.0).text_color(rgb(0xf08188)))
                    });
                content = content.child(
                    card()
                        .bg(rgb(palette::PANEL))
                        .p(rem(24.0))
                        .child(row(25.0).child(screen).child(info)),
                );
            }
        }
        content = content
            .child(div().child(self.action(
                "return-to-library",
                "返回资源库选择壁纸",
                Message::Navigate(Page::Library),
            )))
            .child(muted(
                "显示器断开后会保留设置，重新连接时恢复。缩放和方向由 Wayland 合成器处理。",
            ));
        self.page("displays", content)
    }

    fn settings(&mut self) -> AnyElement {
        let app = self.app;
        let zoom = row(8.0)
            .child(
                self.button(
                    "zoom-out",
                    (app.ui_scale > MIN_UI_SCALE).then_some(Message::Zoom(Zoom::Out)),
                )
                .label("−"),
            )
            .child(
                text(format!("{}%", app.ui_scale), 14.0)
                    .w(rem(52.0))
                    .text_center(),
            )
            .child(
                self.button(
                    "zoom-in",
                    (app.ui_scale < MAX_UI_SCALE).then_some(Message::Zoom(Zoom::In)),
                )
                .label("+"),
            )
            .child(
                self.button(
                    "zoom-reset",
                    (app.ui_scale != DEFAULT_UI_SCALE).then_some(Message::Zoom(Zoom::Reset)),
                )
                .label("重置"),
            );
        let interface = settings_section("界面", [settings_row(text("界面缩放", 14.0), zoom)]);
        let autostart = match app.autostart {
            Some(enabled) => self.switch(
                "autostart",
                "登录时启动",
                enabled,
                (!app.autostart_saving).then_some(Message::Autostart(!enabled)),
            ),
            None => settings_row(text("登录时启动", 14.0), muted("—")),
        };
        let status = if app.engine_connected {
            muted("运行中").into_any_element()
        } else if app.loading {
            muted("正在启动…").into_any_element()
        } else {
            row(12.0)
                .child(muted(if app.engine_start_failed {
                    "启动失败"
                } else {
                    "未运行"
                }))
                .child(self.action("start-engine", "启动", Message::RefreshLibrary))
                .into_any_element()
        };
        let restarting = matches!(app.active_command.as_ref(), Some(("restart_renderer", _)));
        let can_restart = app.engine_connected
            && !app.busy
            && app.state["outputs"].as_object().is_some_and(|outputs| {
                outputs.values().any(|output| output["restartable"] == true)
            });
        let background = settings_section(
            "后台引擎",
            [
                autostart,
                settings_row(text("后台服务", 14.0), status),
                settings_row(
                    text("壁纸引擎", 14.0),
                    self.button(
                        "restart-engine",
                        can_restart.then_some(Message::Command("restart_renderer", json!({}))),
                    )
                    .label(if restarting {
                        "正在重启…"
                    } else {
                        "重启"
                    }),
                ),
            ],
        );
        let fps = app.current_output()["fps"].as_u64().unwrap_or(30);
        let mut playback = vec![settings_row(
            text("壁纸帧率（FPS）", 14.0),
            self.dropdown("fps", &fps.to_string(), [15, 24, 30, 60, 90, 120], |fps| {
                Message::Playback(json!({"fps":fps}))
            }),
        )];
        let policy = &app.state["policy_settings"];
        for (key, label, default) in [
            ("pause_on_session", "锁屏、休眠或切换会话时暂停", true),
            ("pause_on_fullscreen", "有全屏窗口时暂停", true),
            ("pause_on_battery", "使用电池时暂停", false),
            ("mute_on_other_audio", "其他应用发声时静音", true),
        ] {
            let enabled = policy[key].as_bool().unwrap_or(default);
            playback.push(
                self.switch(
                    key,
                    label,
                    enabled,
                    app.engine_connected
                        .then_some(Message::Command("set_policy", json!({key:!enabled}))),
                ),
            );
        }
        let account = &app.service["account"];
        let account_status = column(4.0)
            .child(text(
                if account["logged_in"] == true {
                    format!("已连接 · {}", strv(account, "name"))
                } else if app.service.is_null() && app.service_polling {
                    "正在连接 Steam…".into()
                } else {
                    "未连接".into()
                },
                14.0,
            ))
            .when_some(account["error"].as_str(), |body, error| {
                body.child(muted(error.to_owned()))
            });
        let steam = settings_section(
            "Steam 账号",
            [settings_row(
                account_status,
                self.action(
                    "steam-settings",
                    "打开 Steam",
                    Message::Open("steam://open/main".into()),
                ),
            )],
        );
        let mut compatibility = Vec::new();
        for (key, label) in [
            ("rust_scene", "场景壁纸"),
            ("libmpv", "视频壁纸"),
            ("cef", "网页壁纸"),
        ] {
            let backend = &app.state["backends"][key];
            let status = match backend["available"].as_bool() {
                Some(true) => "已就绪",
                Some(false) => "不可用",
                None => "—",
            };
            let status = muted(status);
            let status = if backend["available"] == false
                && let Some(error) = backend["error"].as_str()
            {
                let error = error.to_owned();
                status
                    .id(format!("backend-{key}"))
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(error.clone()).build(window, cx)
                    })
                    .into_any_element()
            } else {
                status.into_any_element()
            };
            compatibility.push(settings_row(text(label, 14.0), status));
        }
        let allow_apps = policy["allow_applications"] == true;
        compatibility.push(self.switch(
            "allow-applications",
            "允许应用壁纸运行 Windows 程序",
            allow_apps,
            app.engine_connected.then_some(Message::Command(
                "set_policy",
                json!({"allow_applications":!allow_apps}),
            )),
        ));
        let application = &app.state["backends"]["application"];
        if allow_apps
            && application["installed"] == false
            && let Some(reason) = application["reason"].as_str()
        {
            compatibility.push(
                div()
                    .px(rem(16.0))
                    .py(rem(10.0))
                    .child(muted(reason.to_owned())),
            );
        }
        let content = column(20.0)
            .w_full()
            .max_w(rem(720.0))
            .child(text("设置", 28.0))
            .child(interface)
            .child(background)
            .child(settings_section("播放与性能", playback))
            .child(steam)
            .child(settings_section("兼容性", compatibility));
        self.page("settings", div().flex().justify_center().child(content))
    }

    fn switch(&self, id: &str, label: &str, enabled: bool, message: Option<Message>) -> Div {
        let view = self.cx.weak_entity();
        settings_row(
            text(label.to_owned(), 14.0),
            Switch::new(id.to_owned())
                .checked(enabled)
                .disabled(message.is_none())
                .accessibility_label(label.to_owned())
                .when_some(message, |control, message| {
                    control.on_change(move |_, window, cx| {
                        let _ = view.update(cx, |desktop, cx| {
                            desktop.dispatch(message.clone(), window, cx)
                        });
                    })
                }),
        )
    }
}

fn settings_row(label: impl IntoElement, control: impl IntoElement) -> Div {
    row(12.0)
        .px(rem(16.0))
        .py(rem(10.0))
        .child(div().flex_1().child(label))
        .child(control)
}

fn settings_section(title: &str, rows: impl IntoIterator<Item = Div>) -> Div {
    let mut body = column(0.0).w_full();
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            body = body.child(div().px(rem(16.0)).child(rule()));
        }
        body = body.child(row);
    }
    column(8.0)
        .child(text(title.to_owned(), 16.0))
        .child(card().bg(rgb(palette::PANEL)).child(body))
}

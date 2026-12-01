mod color_picker;
mod controls;
mod desktop;
mod engine;
mod filters;
mod icons;
mod motion;
mod palette;
mod previews;
mod services;
mod view;

use engine::{DEFAULT_UI_SCALE, MAX_UI_SCALE, MIN_UI_SCALE};
use filters::{Filters, Group};
use futures::{
    Future, StreamExt,
    stream::{self, BoxStream},
};
use gpui::Hsla;
use previews::Preview;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Library,
    Discover,
    Workshop,
    Downloads,
    Playlists,
    Displays,
    Settings,
}
impl Page {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "library" => Some(Self::Library),
            "discover" => Some(Self::Discover),
            "workshop" => Some(Self::Workshop),
            "downloads" => Some(Self::Downloads),
            "playlists" => Some(Self::Playlists),
            "displays" => Some(Self::Displays),
            "settings" => Some(Self::Settings),
            _ => None,
        }
    }

    fn is_remote(self) -> bool {
        matches!(self, Self::Discover | Self::Workshop)
    }

    fn shows_steam(self) -> bool {
        self.is_remote() || matches!(self, Self::Downloads | Self::Settings)
    }

    fn title(self) -> &'static str {
        match self {
            Self::Library => "我的壁纸",
            Self::Discover => "发现灵感",
            Self::Workshop => "创意工坊",
            Self::Downloads => "下载",
            Self::Playlists => "播放列表",
            Self::Displays => "显示器",
            Self::Settings => "设置",
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Zoom {
    In,
    Out,
    Reset,
}

#[derive(Clone, Debug)]
enum Message {
    Navigate(Page),
    Search(String),
    SearchNow,
    Scope(String),
    ToggleSidebar,
    ToggleFilters,
    ShowNavigation,
    FilterSection(Group),
    FilterTagSearch(String),
    EditFilter(Group, String, bool),
    ApplyFilters,
    ResetFilters,
    RemoveFilter(Group, String),
    ClearFilters,
    Sort(String),
    Page(i32),
    GridResized(gpui::Size<f32>),
    GridScrolled(f32),
    RetryMore,
    Loaded(Result<Value, String>),
    Refresh,
    RefreshLibrary,
    Tick,
    Polled(Result<Value, String>),
    Select(String),
    Properties(String, String, u64, Result<Value, String>),
    CloseDetail,
    Output(String),
    Fit(String),
    Apply,
    Playback(Value),
    Stop,
    Favorite,
    DeleteWallpaper,
    CancelDeleteWallpaper,
    ConfirmDeleteWallpaper,
    Open(String),
    Import(bool),
    Picked(Result<Option<String>, String>),
    Command(&'static str, Value),
    CommandDone(Result<Value, String>),
    Autostart(bool),
    AutostartDone(Result<bool, String>),
    Opened(Result<Value, String>),
    Property(String, Value),
    EditColor(String),
    ColorChanged([f32; 3]),
    ColorHue(f32),
    SaveColor,
    CloseColor,
    ThemeLoaded(u64, Hsla, Option<Preview>),
    ThemeFrame(Instant),
    PropertyText(String, String),
    CommitProperty(String),
    PickProperty(String, bool),
    PropertyPicked(String, String, String, Result<Option<String>, String>),
    ResetProperties,
    PresetName(String),
    SavePreset,
    LoadPreset(String),
    DeletePreset(String),
    Service(Value),
    ServiceDone(String, u64, Result<Value, String>),
    ServicePoll(Result<Option<Value>, String>),
    ExploreLoaded(Result<Value, String>),
    ThumbnailLoaded(u64, String, Option<Preview>),
    SizeLoaded(u64, String, Option<u64>),
    PlaylistSelect(String),
    PlaylistName(String),
    CreatePlaylist,
    RenamePlaylist,
    DeletePlaylist,
    PlaylistAdd,
    PlaylistRemove(usize),
    PlaylistMove(usize, i32),
    PlaylistSaveProperties,
    RotationRandom(bool),
    RotationInterval(String),
    ScheduleStart(String),
    ScheduleEnd(String),
    ScheduleEnabled(bool),
    StartRotation(bool),
    Next,
    Previous,
    PlayPlaylist(Option<String>),
    ToggleQueue,
    PlayQueued(String),
    ShowPlaybackSource,
    PlaybackMode(String),
    AutoRotation(bool),
    PlaybackInterval(u64),
    Dismiss,
    ExpireNotice(Instant),
    Zoom(Zoom),
    Escape,
    Focus(String),
    ScrollGrid(f32),
}

struct Notice {
    error: bool,
    message: String,
    expires_at: Instant,
}
impl Notice {
    fn new(error: bool, message: impl Into<String>) -> Self {
        Self {
            error,
            message: message.into(),
            expires_at: Instant::now() + Duration::from_secs(if error { 8 } else { 3 }),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AssetSize {
    Loading,
    Loaded(Option<u64>),
}

#[derive(Default)]
enum RemoteLoad {
    #[default]
    Idle,
    Searching,
    Appending,
    AppendFailed,
}

struct ThemeFade {
    from: Hsla,
    target: Hsla,
    started: Instant,
}

struct App {
    page: Page,
    catalog: Vec<Value>,
    filtered_catalog: std::cell::OnceCell<Vec<usize>>,
    state: Value,
    library: Value,
    displays: Value,
    selected: Option<String>,
    delete_confirmation: Option<String>,
    properties: Value,
    drafts: BTreeMap<String, String>,
    color_editor: Option<color_picker::Editor>,
    accent: Hsla,
    ui_scale: u16,
    theme_fade: Option<ThemeFade>,
    theme_preview: Option<Preview>,
    ambient: Option<Preview>,
    theme_epoch: u64,
    search: String,
    scope: String,
    filters: Filters,
    filter_draft: Filters,
    filters_open: bool,
    sidebar_collapsed: bool,
    filter_sections: std::collections::BTreeSet<Group>,
    filter_tag_search: String,
    sort: String,
    page_index: usize,
    output: String,
    fit: String,
    loading: bool,
    polling: bool,
    engine_connected: bool,
    engine_start_failed: bool,
    autostart: Option<bool>,
    autostart_saving: bool,
    busy: bool,
    notice: Option<Notice>,
    service: Value,
    remote: Vec<Value>,
    remote_load: RemoteLoad,
    remote_query: Option<Value>,
    grid: view::Grid,
    grid_offset: f32,
    recommendations: Vec<Value>,
    previews: previews::Previews,
    asset_sizes: BTreeMap<String, AssetSize>,
    size_epoch: u64,
    remote_page: usize,
    remote_pages: usize,
    service_busy: bool,
    service_polling: bool,
    search_revision: u64,
    property_epoch: u64,
    commands: VecDeque<(&'static str, Value)>,
    active_command: Option<(&'static str, Value)>,
    service_commands: VecDeque<Value>,
    playlist: String,
    playlist_name: String,
    queue_open: bool,
    preset_name: String,
    rotation_random: bool,
    rotation_interval: String,
    schedule_enabled: bool,
    schedule_start: String,
    schedule_end: String,
}
fn strv<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f)
        .await
        .expect("background task panicked")
}
fn load_task() -> Effects {
    Effects::perform(blocking(engine::load), Message::Loaded)
}

fn autostart_task() -> Effects {
    Effects::perform(
        blocking(|| Ok(engine::autostart_enabled())),
        Message::AutostartDone,
    )
}

#[derive(Default)]
struct Effects(Vec<BoxStream<'static, Message>>);

impl Effects {
    fn none() -> Self {
        Self::default()
    }

    fn perform<T: Send + 'static>(
        work: impl Future<Output = T> + Send + 'static,
        message: impl FnOnce(T) -> Message + Send + 'static,
    ) -> Self {
        Self(vec![
            stream::once(async move { message(work.await) }).boxed(),
        ])
    }

    fn from_stream(work: impl futures::Stream<Item = Message> + Send + 'static) -> Self {
        Self(vec![work.boxed()])
    }

    fn batch(jobs: impl IntoIterator<Item = Self>) -> Self {
        Self(jobs.into_iter().flat_map(|job| job.0).collect())
    }

    fn emit(message: Message) -> Self {
        Self::from_stream(stream::iter([message]))
    }
}

impl App {
    fn new(page: Option<&str>) -> (Self, Effects) {
        let page = page.and_then(Page::from_name).unwrap_or(Page::Library);
        let mut app = Self {
            page,
            catalog: vec![],
            filtered_catalog: std::cell::OnceCell::new(),
            state: Value::Null,
            library: json!({}),
            displays: json!({}),
            selected: None,
            delete_confirmation: None,
            properties: Value::Null,
            drafts: BTreeMap::new(),
            color_editor: None,
            accent: palette::default_accent(),
            ui_scale: engine::load_ui_scale(),
            theme_fade: None,
            theme_preview: None,
            ambient: None,
            theme_epoch: 0,
            search: String::new(),
            scope: "全部作品".into(),
            filters: Filters::default(),
            filter_draft: Filters::default(),
            filters_open: false,
            sidebar_collapsed: false,
            filter_sections: [Group::Kind, Group::Feature, Group::Tag].into(),
            filter_tag_search: String::new(),
            sort: if matches!(page, Page::Discover | Page::Workshop) {
                "热门"
            } else {
                "名称 A–Z"
            }
            .into(),
            page_index: 0,
            output: "全部显示器".into(),
            fit: "填充".into(),
            loading: true,
            polling: false,
            engine_connected: false,
            engine_start_failed: false,
            autostart: None,
            autostart_saving: page == Page::Settings,
            busy: false,
            notice: None,
            service: json!({}),
            remote: vec![],
            remote_load: RemoteLoad::Idle,
            remote_query: None,
            grid: view::Grid::new(gpui::Size::new(1080.0, 720.0)),
            grid_offset: 0.0,
            recommendations: vec![],
            previews: previews::Previews::default(),
            asset_sizes: BTreeMap::new(),
            size_epoch: 0,
            remote_page: 1,
            remote_pages: 1,
            service_busy: false,
            service_polling: false,
            search_revision: 0,
            property_epoch: 0,
            commands: VecDeque::new(),
            active_command: None,
            service_commands: VecDeque::new(),
            playlist: String::new(),
            playlist_name: String::new(),
            queue_open: false,
            preset_name: String::new(),
            rotation_random: false,
            rotation_interval: "30".into(),
            schedule_enabled: false,
            schedule_start: "08:00".into(),
            schedule_end: "23:00".into(),
        };
        let status = app.service_status_task();
        (
            app,
            Effects::batch([
                load_task(),
                if page == Page::Settings {
                    autostart_task()
                } else {
                    Effects::none()
                },
                status,
            ]),
        )
    }
    fn target(&self, mut params: Value) -> Value {
        if self.output != "全部显示器" {
            params["output"] = json!(self.output);
        }
        params
    }
    fn selected_asset(&self) -> Option<&Value> {
        let id = self.selected.as_deref()?;
        self.catalog
            .iter()
            .chain(self.remote.iter())
            .chain(self.recommendations.iter())
            .find(|v| strv(v, "id") == id)
    }
    fn selected_local_asset(&self) -> Option<&Value> {
        let item = self.selected_asset()?;
        if !self.is_remote() {
            return Some(item);
        }
        if item["downloaded"] != true {
            return None;
        }
        self.catalog.iter().find(|local| {
            engine::workshop_id(std::path::Path::new(strv(local, "path"))) == Some(strv(item, "id"))
        })
    }
    fn size_task(&mut self) -> Effects {
        if self.loading {
            return Effects::none();
        }
        let Some(path) = self
            .selected_local_asset()
            .map(|item| strv(item, "path").to_owned())
            .filter(|path| !path.is_empty())
        else {
            return Effects::none();
        };
        if self.asset_sizes.contains_key(&path) {
            return Effects::none();
        }
        self.asset_sizes.insert(path.clone(), AssetSize::Loading);
        let epoch = self.size_epoch;
        Effects::perform(
            blocking(move || {
                let size = engine::asset_size(std::path::Path::new(&path));
                (path, size)
            }),
            move |(path, size)| Message::SizeLoaded(epoch, path, size),
        )
    }
    fn is_remote(&self) -> bool {
        self.selected
            .as_deref()
            .is_some_and(|v| !v.starts_with("we:") && !v.starts_with("local:"))
    }
    fn current_output(&self) -> &Value {
        self.state["outputs"]
            .get(&self.output)
            .or_else(|| {
                self.state["outputs"]
                    .as_object()
                    .and_then(|m| m.values().next())
            })
            .unwrap_or(&Value::Null)
    }
    fn playback_targets(&self) -> Vec<String> {
        self.state["outputs"]
            .as_object()
            .into_iter()
            .flat_map(|outputs| outputs.keys())
            .filter(|name| self.output == "全部显示器" || **name == self.output)
            .cloned()
            .collect()
    }
    fn playback_mixed(&self) -> bool {
        let targets = self.playback_targets();
        let Some(first) = targets.first() else {
            return false;
        };
        targets.iter().skip(1).any(|name| {
            [
                "current",
                "paused",
                "effective_paused",
                "pause_reasons",
                "mute",
                "volume",
                "backend",
            ]
            .iter()
            .any(|key| self.state["outputs"][name][key] != self.state["outputs"][first][key])
                || self.state["rotations"][name]["settings"]
                    != self.state["rotations"][first]["settings"]
        })
    }
    fn playback_source(&self) -> &str {
        let source = self.state["rotations"]
            .get(&self.output)
            .or_else(|| {
                self.state["rotations"]
                    .as_object()
                    .and_then(|m| m.values().next())
            })
            .map(|rotation| strv(&rotation["settings"], "source"))
            .unwrap_or("");
        if source.is_empty() { "library" } else { source }
    }
    fn playback_members(&self, name: &str) -> Vec<String> {
        array(&self.state["rotations"][name]["members"])
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect()
    }

    fn playback_settings(&self, name: &str) -> Value {
        if self.state["rotations"][name]["settings"].is_object() {
            self.state["rotations"][name]["settings"].clone()
        } else {
            json!({"source":"library","enabled":false,"mode":"ordered","interval_seconds":1800,
                "fit":"cover","transition":if motion::reduced() {"cut"} else {"fade"},"schedule":[]})
        }
    }
    fn change_playback_setting(&mut self, key: &str, value: Value) -> Effects {
        let targets = self.playback_targets();
        let tasks = targets
            .into_iter()
            .filter_map(|name| {
                let mut settings = self
                    .commands
                    .iter()
                    .rev()
                    .chain(self.active_command.iter())
                    .find(|(method, params)| *method == "set_rotation" && params["output"] == name)
                    .map(|(_, params)| params["rotation"].clone())
                    .unwrap_or_else(|| self.playback_settings(&name));
                if settings["source"] == "single" {
                    return None;
                }
                settings[key] = value.clone();
                Some(self.command(
                    "set_rotation",
                    json!({"output":name,"rotation":settings,"restart":false}),
                ))
            })
            .collect::<Vec<_>>();
        Effects::batch(tasks)
    }
    fn apply_wallpaper(&mut self, id: String, source: Option<String>) -> Effects {
        let mut params = self.target(json!({"asset_id":id,"fit":match self.fit.as_str(){
            "适应"=>"contain","拉伸"=>"stretch",_=>"cover"
        },"transition":if motion::reduced() {"cut"} else {"fade"}}));
        if let Some(source) = source {
            params["source"] = json!(source);
        }
        self.command("apply", params)
    }
    fn prop_state(&self) -> &Value {
        self.properties["outputs"]
            .get(&self.output)
            .or_else(|| {
                self.properties["outputs"]
                    .as_object()
                    .and_then(|m| m.values().next())
            })
            .unwrap_or(&self.properties)
    }
    fn property_value(&self, key: &str) -> Value {
        self.prop_state()["values"]
            .get(key)
            .or_else(|| self.properties["values"].get(key))
            .cloned()
            .unwrap_or(Value::Null)
    }
    fn can_edit_properties(&self) -> bool {
        let Some(id) = self.selected.as_deref() else {
            return false;
        };
        let Some(outputs) = self.state["outputs"].as_object() else {
            return false;
        };
        let targets: Vec<_> = outputs
            .iter()
            .filter(|(name, _)| self.output == "全部显示器" || **name == self.output)
            .collect();
        !targets.is_empty()
            && targets.iter().all(|(_, v)| {
                v["current"] == id && v["properties_available"] == true && v["pending"].is_null()
            })
    }
    fn favorite(&self, id: &str) -> bool {
        array(&self.library["favorites"])
            .iter()
            .any(|v| v.as_str() == Some(id))
    }
    fn local_title(&self, v: &Value) -> String {
        self.library["titles"][strv(v, "id")]
            .as_str()
            .unwrap_or_else(|| {
                let s = strv(v, "name");
                if s.is_empty() { strv(v, "title") } else { s }
            })
            .into()
    }
    fn filtered(&self) -> Vec<&Value> {
        let indices = self.filtered_catalog.get_or_init(|| {
            let query = self.search.trim().to_lowercase();
            let hidden = array(&self.library["hidden"])
                .iter()
                .filter_map(Value::as_str)
                .collect::<std::collections::BTreeSet<_>>();
            let mut indices: Vec<_> = self
                .catalog
                .iter()
                .enumerate()
                .filter_map(|(index, v)| {
                    let id = strv(v, "id");
                    (!hidden.contains(id)
                        && self.filters.matches(v)
                        && (query.is_empty()
                            || self.local_title(v).to_lowercase().contains(&query)))
                    .then_some(index)
                })
                .collect();
            indices
                .sort_by_cached_key(|&index| self.local_title(&self.catalog[index]).to_lowercase());
            if self.sort == "名称 Z–A" {
                indices.reverse();
            }
            if self.sort == "类型" {
                indices.sort_by_key(|&index| strv(&self.catalog[index], "kind"));
            }
            indices
        });
        indices.iter().map(|&index| &self.catalog[index]).collect()
    }
    fn library_page(&self, count: usize) -> std::ops::Range<usize> {
        let size = self.grid.page_size();
        let page = self.page_index.min(count.div_ceil(size).saturating_sub(1));
        page * size..((page + 1) * size).min(count)
    }

    fn notify(&mut self, result: Result<Value, String>) -> bool {
        match result {
            Ok(value) => {
                if let Some(warning) = value["warning"].as_str() {
                    self.notice = Some(Notice::new(true, warning));
                } else if !self.notice.as_ref().is_some_and(|notice| notice.error) {
                    self.notice = Some(Notice::new(
                        false,
                        value["message"].as_str().unwrap_or("已保存"),
                    ));
                }
                true
            }
            Err(e) => {
                self.notice = Some(Notice::new(true, e));
                false
            }
        }
    }
    fn command(&mut self, method: &'static str, params: Value) -> Effects {
        if self.busy {
            if matches!(method, "set_properties" | "set_playback")
                && let Some((_, queued)) = self.commands.iter_mut().rev().find(|(m, p)| {
                    *m == method
                        && p["output"] == params["output"]
                        && p["asset_id"] == params["asset_id"]
                        && p.get("preset").is_none()
                        && params.get("preset").is_none()
                })
            {
                if method == "set_properties" {
                    if let (Some(to), Some(from)) = (
                        queued["properties"].as_object_mut(),
                        params["properties"].as_object(),
                    ) {
                        to.extend(from.clone());
                    }
                } else if let (Some(to), Some(from)) = (queued.as_object_mut(), params.as_object())
                {
                    to.extend(from.clone());
                }
                return Effects::none();
            }
            self.commands.push_back((method, params));
            return Effects::none();
        }
        self.busy = true;
        self.active_command = Some((method, params.clone()));
        Effects::perform(
            blocking(move || {
                if method == "trash_wallpaper" {
                    engine::trash_wallpaper(strv(&params, "asset_id"))
                } else {
                    engine::request(method, params)
                }
            }),
            Message::CommandDone,
        )
    }
    fn properties_task(&self) -> Effects {
        let Some(id) = self.selected.clone().filter(|v| v.starts_with("we:")) else {
            return Effects::none();
        };
        let params = self.target(json!({"asset_id":id}));
        let output = self.output.clone();
        let epoch = self.property_epoch;
        Effects::perform(blocking(move || engine::properties(params)), move |v| {
            Message::Properties(id.clone(), output.clone(), epoch, v)
        })
    }
    fn service_task(&mut self, mut action: Value) -> Effects {
        if action.get("_revision").is_none() {
            action["_revision"] = json!(self.search_revision);
        }
        if self.service_busy {
            if matches!(action["action"].as_str(), Some("search" | "detail")) {
                self.service_commands
                    .retain(|v| v["action"] != action["action"]);
            }
            self.service_commands.push_back(action);
            return Effects::none();
        }
        self.service_busy = true;
        let kind = strv(&action, "action").to_owned();
        let revision = action["_revision"].as_u64().unwrap_or(0);
        Effects::perform(blocking(move || services::execute(action)), move |v| {
            Message::ServiceDone(kind.clone(), revision, v)
        })
    }
    fn service_status_task(&mut self) -> Effects {
        if self.service_polling {
            return Effects::none();
        }
        self.service_polling = true;
        let visible = self.page.shows_steam();
        Effects::perform(
            blocking(move || services::poll(visible)),
            Message::ServicePoll,
        )
    }
    fn search_task(&mut self) -> Effects {
        self.search_revision += 1;
        self.remote_load = RemoteLoad::Searching;
        self.remote.clear();
        self.remote_page = 1;
        self.remote_pages = 1;
        self.grid_offset = 0.0;
        self.selected = None;
        self.previews.cancel_pending();
        let query = json!({
            "action": "search",
            "text": self.search,
            "filters": self.filters,
            "scope": if self.page == Page::Workshop { self.scope.as_str() } else { "全部作品" },
            "sort": self.sort,
            "page": 1,
            "source": if self.page == Page::Discover
                && !self.filters.tag_groups().iter().any(|group| group.len() > 1)
            {
                "discover"
            } else {
                "steam"
            }
        });
        self.remote_query = Some(query.clone());
        self.service_task(query)
    }
    fn remote_loading(&self) -> bool {
        matches!(
            self.remote_load,
            RemoteLoad::Searching | RemoteLoad::Appending
        )
    }

    fn load_more(&mut self, retry: bool) -> Effects {
        if !self.page.is_remote() || self.remote_page >= self.remote_pages {
            return Effects::none();
        }
        let needs_more = if retry {
            matches!(self.remote_load, RemoteLoad::AppendFailed)
        } else {
            let visible = self.grid.visible_rows(self.grid_offset);
            let rows = self.remote.len().div_ceil(self.grid.columns);
            matches!(self.remote_load, RemoteLoad::Idle)
                && (self.remote.len() < self.grid.page_size()
                    || self.grid.max_offset(self.remote.len()) == 0.0
                    || (self.grid_offset > 0.0 && rows <= visible.end + 2))
        };
        if !needs_more {
            return Effects::none();
        }
        let Some(mut query) = self.remote_query.clone() else {
            return Effects::none();
        };
        query["page"] = json!(self.remote_page + 1);
        query["_append"] = json!(true);
        self.remote_load = RemoteLoad::Appending;
        self.service_task(query)
    }

    fn accept_service(&mut self, value: Value) {
        if let Some(states) = value["item_states"].as_object() {
            for item in self.remote.iter_mut().chain(&mut self.recommendations) {
                if let Some(state) = states.get(strv(item, "id"))
                    && let (Some(item), Some(state)) = (item.as_object_mut(), state.as_object())
                {
                    item.extend(state.clone());
                }
            }
        }
        self.service = value;
    }
    fn preview_items(&self) -> Vec<Value> {
        let mut items: Vec<Value> = match self.page {
            Page::Library => {
                let filtered = self.filtered();
                filtered[self.library_page(filtered.len())]
                    .iter()
                    .map(|&item| item.clone())
                    .collect()
            }
            Page::Discover | Page::Workshop => {
                let rows = self.grid.visible_rows(self.grid_offset);
                let columns = self.grid.columns;
                let first = rows.start * columns;
                self.remote
                    .iter()
                    .skip(first)
                    .take((rows.len() + 1) * columns)
                    .chain(
                        self.remote
                            .iter()
                            .skip(first.saturating_sub(columns))
                            .take(first.min(columns)),
                    )
                    .cloned()
                    .collect()
            }
            Page::Playlists => array(&self.library["playlists"][&self.playlist]["members"])
                .iter()
                .filter_map(|id| self.catalog.iter().find(|item| item["id"] == *id).cloned())
                .collect(),
            _ => Vec::new(),
        };
        let mut priority = if self.page.is_remote() {
            let first_row = items.len().min(self.grid.columns);
            items.drain(..first_row).collect()
        } else {
            Vec::new()
        };
        if let Some(item) = self.selected_asset() {
            priority.push(item.clone());
        }
        if let Some(item) = self
            .catalog
            .iter()
            .find(|item| item["id"] == self.current_output()["current"])
        {
            priority.push(item.clone());
        }
        if self.page == Page::Discover {
            priority.extend(self.recommendations.iter().take(3).cloned());
        }
        priority.extend(items);
        priority
    }
    fn theme_task(&mut self) -> Effects {
        let handle = self
            .catalog
            .iter()
            .find(|item| item["id"] == self.current_output()["current"])
            .and_then(|item| self.previews.get(item))
            .and_then(Clone::clone);
        if self.theme_preview == handle {
            return Effects::none();
        }
        self.theme_preview = handle.clone();
        self.theme_epoch += 1;
        let epoch = self.theme_epoch;
        if let Some(handle) = handle {
            Effects::perform(
                blocking(move || palette::from_preview(&handle)),
                move |(theme, ambient)| Message::ThemeLoaded(epoch, theme, ambient),
            )
        } else {
            self.accent = palette::default_accent();
            self.theme_fade = None;
            self.ambient = None;
            Effects::none()
        }
    }
    fn select_playlist(&mut self, id: String) {
        self.playlist = id;
        self.playlist_name = strv(&self.library["playlists"][&self.playlist], "name").into();
        let rotation = self.state["rotations"]
            .get(&self.output)
            .or_else(|| {
                self.state["rotations"]
                    .as_object()
                    .and_then(|m| m.values().next())
            })
            .cloned()
            .unwrap_or(Value::Null);
        self.rotation_random = strv(&rotation["settings"], "mode") == "random";
        self.rotation_interval = (rotation["settings"]["interval_seconds"]
            .as_u64()
            .unwrap_or(1800)
            / 60)
            .to_string();
        let schedule = array(&rotation["settings"]["schedule"]);
        self.schedule_enabled = !schedule.is_empty();
        if let Some(s) = schedule.first() {
            self.schedule_start = strv(s, "start").into();
            self.schedule_end = strv(s, "end").into();
        }
    }
    fn update(&mut self, message: Message) -> Effects {
        if matches!(
            &message,
            Message::Select(_)
                | Message::CloseDetail
                | Message::Output(_)
                | Message::Navigate(_)
                | Message::DeleteWallpaper
                | Message::ResetProperties
                | Message::LoadPreset(_)
        ) {
            self.color_editor = None;
        }
        if matches!(
            &message,
            Message::Loaded(Ok(_)) | Message::Refresh | Message::RefreshLibrary
        ) {
            self.size_epoch += 1;
            self.asset_sizes.clear();
        }
        if matches!(
            &message,
            Message::Navigate(_)
                | Message::Search(_)
                | Message::ApplyFilters
                | Message::RemoveFilter(..)
                | Message::ClearFilters
                | Message::Sort(_)
                | Message::Loaded(_)
        ) {
            self.filtered_catalog.take();
        }
        let refresh_previews = matches!(
            &message,
            Message::Navigate(_)
                | Message::Search(_)
                | Message::ApplyFilters
                | Message::RemoveFilter(..)
                | Message::ClearFilters
                | Message::Sort(_)
                | Message::Page(_)
                | Message::GridResized(_)
                | Message::Loaded(_)
                | Message::Select(_)
                | Message::CloseDetail
                | Message::Polled(_)
                | Message::CommandDone(_)
                | Message::ServiceDone(..)
                | Message::ExploreLoaded(_)
                | Message::PlaylistSelect(_)
                | Message::Refresh
                | Message::RefreshLibrary
                | Message::Output(_)
        );
        let check_more = matches!(
            message,
            Message::GridResized(_) | Message::GridScrolled(_) | Message::ServiceDone(..)
        );
        let task = self.update_inner(message);
        let more = if check_more {
            self.load_more(false)
        } else {
            Effects::none()
        };
        if self.color_editor.is_some() && !self.can_edit_properties() {
            self.color_editor = None;
        }
        if refresh_previews {
            Effects::batch([
                task,
                more,
                self.previews.load(self.preview_items()),
                self.size_task(),
                self.theme_task(),
            ])
        } else {
            Effects::batch([task, more, self.theme_task()])
        }
    }
    fn update_inner(&mut self, message: Message) -> Effects {
        match message {
            Message::Navigate(page) => {
                self.search_revision += 1;
                self.remote_load = RemoteLoad::Idle;
                self.grid_offset = 0.0;
                self.service_commands
                    .retain(|action| !matches!(strv(action, "action"), "search" | "detail"));
                self.page = page;
                self.page_index = 0;
                self.search.clear();
                self.filters = Filters::default();
                self.filter_draft = Filters::default();
                self.filter_tag_search.clear();
                self.filters_open = false;
                self.selected = None;
                self.delete_confirmation = None;
                self.notice = None;
                if page.is_remote() {
                    self.sort = "热门".into();
                    let search = self.search_task();
                    if page == Page::Discover && self.recommendations.is_empty() {
                        return Effects::batch([
                            search,
                            Effects::perform(
                                blocking(|| {
                                    services::execute(json!({
                                    "action":"explore"
                                    }
                                    ))
                                }),
                                Message::ExploreLoaded,
                            ),
                        ]);
                    }
                    return search;
                }
                self.sort = "名称 A–Z".into();
                if page.shows_steam() {
                    let status = self.service_status_task();
                    if page == Page::Settings && self.autostart.is_none() && !self.autostart_saving
                    {
                        self.autostart_saving = true;
                        return Effects::batch([status, autostart_task()]);
                    }
                    return status;
                }
            }

            Message::Search(s) => {
                self.search = s;
                self.page_index = 0;
            }

            Message::Scope(scope) => {
                self.scope = scope;
                return self.search_task();
            }

            Message::SearchNow => {
                if self.page.is_remote() {
                    return self.search_task();
                }
            }

            Message::ToggleSidebar => self.sidebar_collapsed = !self.sidebar_collapsed,
            Message::ToggleFilters => self.filters_open = !self.filters_open,
            Message::ShowNavigation => {
                self.filters_open = false;
                self.sidebar_collapsed = false;
            }
            Message::FilterSection(group) => {
                if !self.filter_sections.remove(&group) {
                    self.filter_sections.insert(group);
                }
            }
            Message::FilterTagSearch(value) => self.filter_tag_search = value,
            Message::EditFilter(group, value, enabled) => {
                self.filter_draft.set(group, value, enabled)
            }
            Message::ResetFilters => self.filter_draft = Filters::default(),
            Message::ApplyFilters | Message::ClearFilters | Message::RemoveFilter(..) => {
                match message {
                    Message::ApplyFilters => self.filters = self.filter_draft.clone(),
                    Message::ClearFilters => {
                        self.filters = Filters::default();
                        self.filter_draft = Filters::default();
                    }
                    Message::RemoveFilter(group, value) => {
                        self.filters.set(group, value.clone(), false);
                        self.filter_draft.set(group, value, false);
                    }
                    _ => unreachable!(),
                }
                self.page_index = 0;
                self.grid_offset = 0.0;
                if self.page.is_remote() {
                    return self.search_task();
                }
                return Effects::emit(Message::ScrollGrid(0.0));
            }

            Message::Sort(v) => {
                self.sort = v;
                self.page_index = 0;
                if self.page.is_remote() {
                    return self.search_task();
                }
            }

            Message::GridResized(size) => {
                let previous = self.grid;
                self.grid = view::Grid::new(size);
                let page_size = self.grid.page_size();
                if self.page == Page::Library && page_size != previous.page_size() {
                    let first = self.page_index * previous.page_size();
                    self.page_index = (first / page_size)
                        .min(self.filtered().len().div_ceil(page_size).saturating_sub(1));
                }
                if self.page.is_remote() && self.grid_offset > 0.0 {
                    let row = self.grid_offset / previous.row_stride();
                    let item = row.floor() as usize * previous.columns;
                    let offset =
                        ((item / self.grid.columns) as f32 + row.fract()) * self.grid.row_stride();
                    let offset = offset.min(self.grid.max_offset(self.remote.len()));
                    if offset != self.grid_offset {
                        self.grid_offset = offset;
                        return Effects::emit(Message::ScrollGrid(offset));
                    }
                }
            }

            Message::GridScrolled(offset) => {
                let old_rows = self.grid.visible_rows(self.grid_offset);
                self.grid_offset = offset;
                if self.page.is_remote() && old_rows != self.grid.visible_rows(offset) {
                    return self.previews.load(self.preview_items());
                }
            }

            Message::Page(delta) => {
                self.page_index = self.page_index.saturating_add_signed(delta as isize);
            }

            Message::RetryMore => return self.load_more(true),

            Message::Refresh => {
                if self.page.is_remote() {
                    self.previews.retry_failed();
                    return self.search_task();
                }
                self.previews.clear();
                self.loading = true;
                return load_task();
            }

            Message::Loaded(result) => {
                self.loading = false;
                match result {
                    Ok(v) => {
                        self.engine_connected = true;
                        self.engine_start_failed = false;
                        self.previews.clear();
                        self.state = v["state"].clone();
                        self.catalog = array(&v["catalog"]).to_vec();
                        self.library = v["library"].clone();
                        self.displays = v["displays"].clone();
                        if self.playlist.is_empty()
                            && let Some(id) = self.library["playlists"]
                                .as_object()
                                .and_then(|m| m.keys().next())
                                .cloned()
                        {
                            self.select_playlist(id);
                        }

                        if self.selected.is_none() && self.page == Page::Library {
                            self.selected =
                                self.current_output()["current"].as_str().map(String::from);
                            return self.properties_task();
                        }

                        if self.page.is_remote() && self.remote.is_empty() && !self.remote_loading()
                        {
                            let search = self.search_task();
                            if self.page == Page::Discover && self.recommendations.is_empty() {
                                return Effects::batch([
                                    search,
                                    Effects::perform(
                                        blocking(|| services::execute(json!({"action":"explore"}))),
                                        Message::ExploreLoaded,
                                    ),
                                ]);
                            }
                            return search;
                        }
                    }
                    Err(e) => {
                        self.engine_start_failed = !self.engine_connected;
                        self.notice = Some(Notice::new(true, e));
                    }
                }
            }

            Message::RefreshLibrary => {
                self.loading = true;
                return load_task();
            }

            Message::Tick => {
                let mut tasks = vec![];

                if !self.polling && !self.loading {
                    self.polling = true;
                    tasks.push(Effects::perform(blocking(engine::status), Message::Polled));
                }

                if !self.service_busy {
                    tasks.push(self.service_status_task());
                }

                return Effects::batch(tasks);
            }

            Message::Polled(result) => {
                self.polling = false;
                match result {
                    Ok(v) => {
                        self.engine_connected = true;
                        self.engine_start_failed = false;
                        self.state = v["state"].clone();
                        if !self.busy && self.library != self.state["library"] {
                            self.filtered_catalog.take();
                            self.library = self.state["library"].clone();
                        }

                        if self.output != "全部显示器"
                            && self.state["outputs"][&self.output].is_null()
                        {
                            self.output = "全部显示器".into();
                            self.notice =
                                Some(Notice::new(false, "显示器已断开，已保留它的壁纸设置。"));
                        }
                    }
                    Err(e) => {
                        if std::mem::take(&mut self.engine_connected) && self.notice.is_none() {
                            self.notice = Some(Notice::new(true, e));
                        }
                    }
                }
            }

            Message::Select(id) => {
                self.delete_confirmation = None;
                self.property_epoch += 1;
                self.selected = Some(id.clone());
                self.properties = Value::Null;
                self.drafts.clear();
                self.preset_name.clear();
                if self.is_remote() {
                    return self.service_task(json!({
                    "action":"detail","id":id
                    }
                    ));
                }
                return self.properties_task();
            }

            Message::Properties(id, output, epoch, result) => {
                if self.selected.as_deref() == Some(&id)
                    && self.output == output
                    && self.property_epoch == epoch
                {
                    match result {
                        Ok(v) => {
                            self.properties = v;
                            self.drafts.clear();
                            for def in array(&self.properties["definitions"]) {
                                let key = strv(def, "key");
                                let value = self.property_value(key);
                                let s = value
                                    .as_str()
                                    .map(String::from)
                                    .unwrap_or_else(|| value.to_string());
                                self.drafts.insert(key.into(), s);
                            }
                        }
                        Err(e) => self.notice = Some(Notice::new(true, e)),
                    }
                }
            }

            Message::CloseDetail => {
                self.selected = None;
                self.delete_confirmation = None;
            }
            Message::Output(v) => {
                self.output = v;
                self.property_epoch += 1;
                self.fit = match strv(self.current_output(), "fit") {
                    "contain" => "适应",
                    "stretch" => "拉伸",
                    _ => "填充",
                }
                .into();
                self.select_playlist(self.playlist.clone());
                return self.properties_task();
            }

            Message::Fit(v) => self.fit = v,
            Message::Apply => {
                if let Some(id) = self.selected.clone() {
                    let source = (self.page == Page::Playlists
                        && array(&self.library["playlists"][&self.playlist]["members"])
                            .iter()
                            .any(|member| member.as_str() == Some(&id)))
                    .then(|| self.playlist.clone());
                    return self.apply_wallpaper(id, source);
                }
            }

            Message::Playback(mut patch) => {
                patch = self.target(patch);
                return self.command("set_playback", patch);
            }

            Message::Stop => return self.command("release", self.target(json!({}))),
            Message::Favorite => {
                if let Some(id) = self.selected.clone() {
                    let favorite = !self.favorite(&id);
                    return self.command(
                        "edit_library",
                        json!({
                        "action":"favorite","asset_id":id,"favorite":favorite
                        }
                        ),
                    );
                }
            }

            Message::DeleteWallpaper => {
                if !self.busy
                    && !self.loading
                    && !self.is_remote()
                    && let Some(item) = self.selected_asset()
                {
                    self.delete_confirmation = Some(strv(item, "id").into());
                }
            }
            Message::CancelDeleteWallpaper => self.delete_confirmation = None,
            Message::ConfirmDeleteWallpaper => {
                if self.busy {
                    return Effects::none();
                }
                if let Some(id) = self.delete_confirmation.take()
                    && self.selected.as_deref() == Some(&id)
                    && self.catalog.iter().any(|item| strv(item, "id") == id)
                {
                    self.notice = None;
                    return self.command("trash_wallpaper", json!({"asset_id":id}));
                }
            }

            Message::Open(path) => {
                return Effects::perform(
                    async move { engine::open(&path).await.map(|_| json!({})) },
                    Message::Opened,
                );
            }
            Message::Import(directory) => {
                return Effects::perform(engine::pick(directory), Message::Picked);
            }
            Message::Picked(result) => match result {
                Ok(Some(path)) => {
                    return self.command(
                        "edit_library",
                        json!({
                        "action":"import","path":path
                        }
                        ),
                    );
                }
                Ok(None) => {}
                Err(e) => self.notice = Some(Notice::new(true, e)),
            },
            Message::Command(method, params) => return self.command(method, params),
            Message::Autostart(enabled) if !self.autostart_saving => {
                self.autostart_saving = true;
                return Effects::perform(
                    blocking(move || engine::set_autostart(enabled)),
                    Message::AutostartDone,
                );
            }
            Message::Autostart(_) => {}
            Message::AutostartDone(result) => {
                self.autostart_saving = false;
                match result {
                    Ok(enabled) => self.autostart = Some(enabled),
                    Err(error) => self.notice = Some(Notice::new(true, error)),
                }
            }
            Message::Opened(result) => {
                if let Err(error) = result {
                    self.notice = Some(Notice::new(true, error));
                }
            }

            Message::CommandDone(mut result) => {
                self.busy = false;
                let active = self.active_command.take();
                if let Some(("restart_renderer", _)) = active.as_ref()
                    && let Ok(reply) = &mut result
                {
                    reply["message"] = json!("壁纸引擎已重启");
                }
                let deleting = active.as_ref().filter(|(m, _)| *m == "trash_wallpaper");
                if let Ok(reply) = &result {
                    if let Some((_, params)) = deleting {
                        let id = strv(params, "asset_id");
                        self.filtered_catalog.take();
                        self.catalog.retain(|item| strv(item, "id") != id);
                        if self.selected.as_deref() == Some(id) {
                            self.selected = None;
                            self.properties = Value::Null;
                            self.drafts.clear();
                            self.property_epoch += 1;
                        }
                        if let Some(service) = reply.get("service") {
                            self.accept_service(service.clone());
                        }
                    }
                    if self.commands.is_empty()
                        && let Some(library) = reply.get("library")
                        && self.library != *library
                    {
                        self.filtered_catalog.take();
                        self.library = library.clone();
                    }

                    if let Some(id) = reply["created"].as_str() {
                        self.select_playlist(id.into());
                    } else if !self.library["playlists"]
                        .as_object()
                        .is_some_and(|lists| lists.contains_key(&self.playlist))
                        && let Some(id) = self.library["playlists"]
                            .as_object()
                            .and_then(|m| m.keys().next())
                            .cloned()
                    {
                        self.select_playlist(id);
                    } else if self.library["playlists"]
                        .as_object()
                        .is_some_and(|lists| lists.is_empty())
                    {
                        self.playlist.clear();
                        self.playlist_name.clear();
                    }
                }
                if deleting.is_some() && result.is_ok() {
                    self.page_index = self.page_index.min(
                        self.filtered()
                            .len()
                            .div_ceil(self.grid.page_size())
                            .saturating_sub(1),
                    );
                }
                let quiet = active
                    .as_ref()
                    .is_some_and(|(m, _)| matches!(*m, "set_playback" | "set_properties"));
                let ok = if result.is_ok() && quiet {
                    true
                } else {
                    self.notify(result)
                };
                if let Some((method, params)) = self.commands.pop_front() {
                    return self.command(method, params);
                }

                if deleting.is_some() {
                    return Effects::batch([load_task(), self.properties_task()]);
                }
                if ok {
                    let refresh = if active.as_ref().is_some_and(|(method, params)| {
                        *method == "edit_library" && params["action"] == "import"
                    }) {
                        load_task()
                    } else {
                        Effects::perform(blocking(engine::status), Message::Polled)
                    };
                    return Effects::batch([refresh, self.properties_task()]);
                } else {
                    return self.properties_task();
                }
            }

            Message::ThemeLoaded(epoch, theme, ambient) => {
                if epoch == self.theme_epoch {
                    self.ambient = ambient;
                    if motion::reduced() || self.accent == theme {
                        self.accent = theme;
                        self.theme_fade = None;
                    } else {
                        self.theme_fade = Some(ThemeFade {
                            from: self.accent,
                            target: theme,
                            started: Instant::now(),
                        });
                    }
                }
            }
            Message::ThemeFrame(now) => {
                if let Some(fade) = &self.theme_fade {
                    let progress = now.saturating_duration_since(fade.started).as_secs_f32() / 0.24;
                    if progress >= 1.0 || motion::reduced() {
                        self.accent = self.theme_fade.take().unwrap().target;
                    } else {
                        self.accent = motion::linear_color(
                            fade.from,
                            fade.target,
                            motion::smoothstep(progress),
                        );
                    }
                }
            }
            Message::EditColor(key) => {
                if self.can_edit_properties()
                    && array(&self.properties["definitions"]).iter().any(|def| {
                        strv(def, "key") == key && def["type"] == "color" && def["editable"] == true
                    })
                {
                    self.color_editor = Some(color_picker::Editor::new(
                        key.clone(),
                        &self.property_value(&key),
                    ));
                    return Effects::emit(Message::Focus("color-field".into()));
                }
            }
            Message::ColorChanged(hsv) => {
                if let Some(editor) = &mut self.color_editor {
                    editor.hsv = hsv.map(|v| {
                        if v.is_finite() {
                            v.clamp(0.0, 1.0)
                        } else {
                            0.0
                        }
                    });
                }
            }
            Message::ColorHue(hue) => {
                if let Some(editor) = &mut self.color_editor {
                    editor.hsv[0] = hue.clamp(0.0, 1.0);
                }
            }
            Message::SaveColor => {
                if let Some(editor) = self.color_editor.take()
                    && self.can_edit_properties()
                {
                    let focus = format!("color-swatch-{}", editor.key);
                    return Effects::batch([
                        self.update(Message::Property(
                            editor.key,
                            json!(color_picker::rgb(editor.hsv)),
                        )),
                        Effects::emit(Message::Focus(focus)),
                    ]);
                }
            }
            Message::CloseColor => {
                if let Some(editor) = self.color_editor.take() {
                    return Effects::emit(Message::Focus(format!("color-swatch-{}", editor.key)));
                }
            }
            Message::Property(key, value) => {
                if let Some(id) = self.selected.clone() {
                    self.property_epoch += 1;
                    if let Some(outputs) = self.properties["outputs"].as_object_mut() {
                        for (name, output) in outputs {
                            if self.output == "全部显示器" || *name == self.output {
                                output["values"][&key] = value.clone();
                            }
                        }
                    }
                    self.drafts.insert(
                        key.clone(),
                        value
                            .as_str()
                            .map(String::from)
                            .unwrap_or_else(|| value.to_string()),
                    );
                    return self.command(
                        "set_properties",
                        self.target(json!({
                        "asset_id":id,"properties":{
                        key:value
                        }

                        }
                        )),
                    );
                }
            }

            Message::PropertyText(key, value) => {
                self.drafts.insert(key, value);
            }

            Message::CommitProperty(key) => {
                let value = self.drafts.get(&key).cloned().unwrap_or_default();
                let ty = array(&self.properties["definitions"])
                    .iter()
                    .find(|d| strv(d, "key") == key)
                    .map(|d| strv(d, "type"))
                    .unwrap_or("");
                let value = if ty == "slider" {
                    match serde_json::from_str::<Value>(&value) {
                        Ok(v) => v,
                        Err(_) => {
                            self.notice = Some(Notice::new(true, "请输入有效数值。"));
                            return Effects::none();
                        }
                    }
                } else {
                    json!(value)
                };
                return self.update(Message::Property(key, value));
            }

            Message::PickProperty(key, directory) => {
                let id = self.selected.clone().unwrap_or_default();
                let output = self.output.clone();
                return Effects::perform(engine::pick(directory), move |v| {
                    Message::PropertyPicked(key.clone(), id.clone(), output.clone(), v)
                });
            }
            Message::PropertyPicked(key, id, output, result) => {
                if self.selected.as_deref() != Some(&id) || self.output != output {
                    return Effects::none();
                }
                match result {
                    Ok(Some(path)) => return self.update(Message::Property(key, json!(path))),
                    Ok(None) => {}
                    Err(e) => self.notice = Some(Notice::new(true, e)),
                }
            }

            Message::ResetProperties => {
                if let Some(id) = self.selected.clone() {
                    let properties: serde_json::Map<_, _> = array(&self.properties["definitions"])
                        .iter()
                        .filter(|d| d["editable"] == true)
                        .map(|d| (strv(d, "key").into(), Value::Null))
                        .collect();
                    return self.command(
                        "set_properties",
                        self.target(json!({
                        "asset_id":id,"properties":properties
                        }
                        )),
                    );
                }
            }

            Message::PresetName(s) => self.preset_name = s,
            Message::SavePreset => {
                if let Some(id) = self.selected.clone() {
                    return self.command("edit_library",json!({
"action":"save_preset","asset_id":id,"name":self.preset_name.trim(),"properties":self.prop_state()["values"]
}
));
                }
            }

            Message::LoadPreset(name) => {
                if let Some(id) = self.selected.clone() {
                    return self.command(
                        "set_properties",
                        self.target(json!({
                        "asset_id":id,"preset":name
                        }
                        )),
                    );
                }
            }

            Message::DeletePreset(name) => {
                if let Some(id) = self.selected.clone() {
                    return self.command(
                        "edit_library",
                        json!({
                        "action":"delete_preset","asset_id":id,"name":name
                        }
                        ),
                    );
                }
            }

            Message::Service(action) => return self.service_task(action),
            Message::ServiceDone(kind, revision, result) => {
                self.service_busy = false;
                let mut tasks = Vec::new();
                match result {
                    Ok(v) => {
                        if kind == "search" && revision == self.search_revision {
                            let appending = matches!(self.remote_load, RemoteLoad::Appending);
                            let mut seen: std::collections::BTreeSet<_> = self
                                .remote
                                .iter()
                                .map(|item| strv(item, "id").to_owned())
                                .collect();
                            self.remote.extend(
                                array(&v["items"])
                                    .iter()
                                    .filter(|item| seen.insert(strv(item, "id").to_owned()))
                                    .cloned(),
                            );
                            self.remote_page = v["page"]
                                .as_u64()
                                .unwrap_or((self.remote_page + usize::from(appending)) as u64)
                                .max(self.remote_page as u64)
                                as usize;
                            self.remote_pages = v["total_pages"]
                                .as_u64()
                                .unwrap_or(1)
                                .clamp(1, services::MAX_SEARCH_PAGE)
                                as usize;
                            self.remote_load = RemoteLoad::Idle;
                            if !appending {
                                tasks.push(Effects::emit(Message::ScrollGrid(0.0)));
                            }
                        } else if kind == "search" {
                        } else if kind == "detail" {
                            let item = &v["item"];
                            for old in self
                                .remote
                                .iter_mut()
                                .chain(&mut self.recommendations)
                                .filter(|a| a["id"] == item["id"])
                            {
                                let cover_previews = old.get_mut("cover_previews").map(Value::take);
                                *old = item.clone();
                                if let Some(previews) = cover_previews {
                                    old["cover_previews"] = previews;
                                }
                            }
                        } else {
                            self.notice = Some(Notice::new(
                                false,
                                v["message"].as_str().unwrap_or("操作已完成"),
                            ));
                        }

                        if v.get("account").is_some() {
                            self.accept_service(v);
                        }
                    }
                    Err(e) if kind != "search" || revision == self.search_revision => {
                        if kind == "search" {
                            self.remote_load = if matches!(self.remote_load, RemoteLoad::Appending)
                            {
                                RemoteLoad::AppendFailed
                            } else {
                                RemoteLoad::Idle
                            };
                        }
                        self.notice = Some(Notice::new(true, e));
                    }
                    Err(_) => {}
                }

                if let Some(action) = self.service_commands.pop_front() {
                    tasks.push(self.service_task(action));
                }
                return Effects::batch(tasks);
            }

            Message::ExploreLoaded(result) => {
                if let Ok(value) = result {
                    self.recommendations = array(&value["items"]).to_vec();
                }
            }

            Message::SizeLoaded(epoch, path, size) => {
                if epoch == self.size_epoch {
                    self.asset_sizes.insert(path, AssetSize::Loaded(size));
                }
            }

            Message::ThumbnailLoaded(generation, source, handle) => {
                self.previews.accept(generation, source, handle);
            }

            Message::ServicePoll(result) => {
                self.service_polling = false;
                match result {
                    Ok(Some(v)) => {
                        let finished = |v: &Value| {
                            array(&v["jobs"])
                                .iter()
                                .filter(|j| matches!(strv(j, "status"), "completed" | "installed"))
                                .map(|j| strv(j, "id").to_owned())
                                .collect::<Vec<_>>()
                        };
                        let changed = finished(&v) != finished(&self.service);
                        self.accept_service(v);
                        if changed {
                            return load_task();
                        }
                    }
                    Err(e) => {
                        self.service["account"]["error"] = json!(e);
                    }
                    Ok(None) if self.page.shows_steam() => return self.service_status_task(),
                    Ok(None) => {}
                }
            }

            Message::PlaylistSelect(id) => self.select_playlist(id),
            Message::PlaylistName(s) => self.playlist_name = s,
            Message::CreatePlaylist => {
                return self.command(
                    "edit_library",
                    json!({
                    "action":"create_playlist","name":self.playlist_name.trim()
                    }
                    ),
                );
            }
            Message::RenamePlaylist => {
                return self.command(
                    "edit_library",
                    json!({
                    "action":"rename_playlist","id":self.playlist,"name":self.playlist_name.trim()
                    }
                    ),
                );
            }
            Message::DeletePlaylist => {
                if self.busy || self.playlist.is_empty() {
                    return Effects::none();
                }
                let id = self.playlist.clone();
                return self.command(
                    "edit_library",
                    json!({
                    "action":"delete_playlist","id":id
                    }
                    ),
                );
            }

            Message::PlaylistAdd => {
                if let Some(id) = self.selected.clone() {
                    let mut members =
                        array(&self.library["playlists"][&self.playlist]["members"]).to_vec();
                    if !members.iter().any(|v| v == &id) {
                        members.push(json!(id));
                    }
                    self.library["playlists"][&self.playlist]["members"] = json!(members);
                    return self.command(
                        "edit_library",
                        json!({
                        "action":"playlist_members","id":self.playlist,"members":members
                        }
                        ),
                    );
                }
            }

            Message::PlaylistRemove(index) => {
                let mut members =
                    array(&self.library["playlists"][&self.playlist]["members"]).to_vec();
                if index < members.len() {
                    members.remove(index);
                }
                self.library["playlists"][&self.playlist]["members"] = json!(members);
                return self.command(
                    "edit_library",
                    json!({
                    "action":"playlist_members","id":self.playlist,"members":members
                    }
                    ),
                );
            }

            Message::PlaylistMove(index, delta) => {
                let mut members =
                    array(&self.library["playlists"][&self.playlist]["members"]).to_vec();
                let next = index as i32 + delta;
                if index < members.len() && next >= 0 && (next as usize) < members.len() {
                    members.swap(index, next as usize);
                }
                self.library["playlists"][&self.playlist]["members"] = json!(members);
                return self.command(
                    "edit_library",
                    json!({
                    "action":"playlist_members","id":self.playlist,"members":members
                    }
                    ),
                );
            }

            Message::PlaylistSaveProperties => {
                if let Some(id) = self.selected.clone() {
                    return self.command("edit_library",json!({
"action":"playlist_properties","id":self.playlist,"asset_id":id,"properties":self.prop_state()["values"]
}
));
                }
            }

            Message::RotationRandom(v) => self.rotation_random = v,
            Message::RotationInterval(v) => self.rotation_interval = v,
            Message::ScheduleStart(v) => self.schedule_start = v,
            Message::ScheduleEnd(v) => self.schedule_end = v,
            Message::ScheduleEnabled(v) => self.schedule_enabled = v,
            Message::StartRotation(enabled) => {
                if !enabled {
                    let tasks = self
                        .playback_targets()
                        .into_iter()
                        .filter_map(|name| {
                            let mut settings = self.playback_settings(&name);
                            if settings["source"] != self.playlist {
                                return None;
                            }
                            settings["enabled"] = json!(false);
                            Some(self.command(
                                "set_rotation",
                                json!({"output":name,"rotation":settings,"restart":false}),
                            ))
                        })
                        .collect::<Vec<_>>();
                    return Effects::batch(tasks);
                }
                let seconds = match self
                    .rotation_interval
                    .parse::<u64>()
                    .ok()
                    .and_then(|v| v.checked_mul(60))
                    .filter(|v| (10..=86400).contains(v))
                {
                    Some(v) => v,
                    None => {
                        self.notice = Some(Notice::new(true, "轮换周期需要是 1–1440 分钟。"));
                        return Effects::none();
                    }
                };
                let schedule = if self.schedule_enabled {
                    json!([{
                    "start":self.schedule_start,"end":self.schedule_end,"days":[1,2,3,4,5,6,7]
                    }
                    ])
                } else {
                    json!([])
                };
                return self.command("set_rotation",self.target(json!({
"rotation":{
"enabled":enabled,"source":self.playlist,"mode":if self.rotation_random{
"random"
}
else{
"ordered"
}
,"interval_seconds":seconds,"fit":"cover","transition":if motion::reduced() { "cut" } else { "fade" },"schedule":schedule
}

}
)));
            }

            Message::Next | Message::Previous => {
                let previous = matches!(message, Message::Previous);
                let targets = self.playback_targets();
                let tasks = targets
                    .into_iter()
                    .filter_map(|name| {
                        if self.state["outputs"][&name]["current"]
                            .as_str()
                            .is_none_or(str::is_empty)
                            || self.playback_members(&name).is_empty()
                            || previous && self.state["rotations"][&name]["can_previous"] == false
                        {
                            return None;
                        }
                        Some(self.command(
                            if previous {
                                "rotation_previous"
                            } else {
                                "rotation_next"
                            },
                            json!({"output":name}),
                        ))
                    })
                    .collect::<Vec<_>>();
                return Effects::batch(tasks);
            }
            Message::PlayPlaylist(id) => {
                let id = id.or_else(|| {
                    array(&self.library["playlists"][&self.playlist]["members"])
                        .iter()
                        .filter_map(Value::as_str)
                        .find(|id| {
                            self.catalog
                                .iter()
                                .any(|item| strv(item, "id") == *id && item["error"].is_null())
                                && !array(&self.library["hidden"])
                                    .iter()
                                    .any(|hidden| hidden.as_str() == Some(*id))
                        })
                        .map(String::from)
                });
                if let Some(id) = id {
                    return self.apply_wallpaper(id, Some(self.playlist.clone()));
                }
            }
            Message::ToggleQueue => self.queue_open = !self.queue_open,
            Message::PlayQueued(id) => {
                if !self.playback_mixed() {
                    let name = self
                        .playback_targets()
                        .into_iter()
                        .next()
                        .unwrap_or_default();
                    let settings = self.playback_settings(&name);
                    return self.command("apply", self.target(json!({
                        "asset_id":id,"source":self.playback_source(),"fit":settings["fit"],
                        "transition":if motion::reduced() { json!("cut") } else { settings["transition"].clone() }
                    })));
                }
            }
            Message::ShowPlaybackSource => {
                if !self.playback_mixed() {
                    let source = self.playback_source().to_owned();
                    let current = strv(self.current_output(), "current").to_owned();
                    self.queue_open = false;
                    if self.library["playlists"][&source].is_object() {
                        self.select_playlist(source);
                        let index = array(&self.library["playlists"][&self.playlist]["members"])
                            .iter()
                            .position(|id| id.as_str() == Some(&current))
                            .unwrap_or(0);
                        let navigate = self.update(Message::Navigate(Page::Playlists));
                        return Effects::batch([
                            navigate,
                            Effects::emit(Message::Focus(format!("playlist-item-{index}"))),
                        ]);
                    }
                    let navigate = self.update(Message::Navigate(Page::Library));
                    if !current.is_empty() {
                        self.page_index = self
                            .filtered()
                            .iter()
                            .position(|item| strv(item, "id") == current)
                            .unwrap_or(0)
                            / self.grid.page_size();
                        return Effects::batch([navigate, self.update(Message::Select(current))]);
                    }
                    return navigate;
                }
            }
            Message::PlaybackMode(mode) => {
                return self.change_playback_setting(
                    "mode",
                    json!(if mode == "随机挑选" {
                        "random"
                    } else {
                        "ordered"
                    }),
                );
            }
            Message::AutoRotation(enabled) => {
                return self.change_playback_setting("enabled", json!(enabled));
            }
            Message::PlaybackInterval(minutes) => {
                return self.change_playback_setting("interval_seconds", json!(minutes * 60));
            }

            Message::Dismiss => self.notice = None,
            Message::ExpireNotice(now) => {
                if self
                    .notice
                    .as_ref()
                    .is_some_and(|notice| now >= notice.expires_at)
                {
                    self.notice = None;
                }
            }
            Message::Zoom(zoom) => {
                let scale = match zoom {
                    Zoom::In => (self.ui_scale + 10).min(MAX_UI_SCALE),
                    Zoom::Out => (self.ui_scale - 10).max(MIN_UI_SCALE),
                    Zoom::Reset => DEFAULT_UI_SCALE,
                };
                if scale != self.ui_scale {
                    self.ui_scale = scale;
                    if let Err(error) = engine::save_ui_scale(scale) {
                        self.notice = Some(Notice::new(true, format!("无法保存界面缩放：{error}")));
                    }
                }
            }
            Message::Escape => {
                if self.color_editor.is_some() {
                    return self.update(Message::CloseColor);
                }
                if self.queue_open {
                    self.queue_open = false;
                } else if self.filters_open {
                    self.filters_open = false;
                } else if self.delete_confirmation.take().is_none() {
                    self.selected = None;
                    self.notice = None;
                }
            }
            Message::Focus(_) | Message::ScrollGrid(_) => {}
        }

        Effects::none()
    }
}

pub use desktop::run;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workshop_fills_a_large_viewport_from_the_submitted_query() {
        let (mut app, _) = App::new(None);
        app.loading = false;
        let _ = app.update(Message::Navigate(Page::Workshop));
        let _ = app.update(Message::Search("ocean".into()));
        let _ = app.update(Message::SearchNow);
        let revision = app.search_revision;
        let _ = app.update(Message::Search("unsubmitted".into()));
        let _ = app.update(Message::GridResized(gpui::Size::new(3524.0, 1936.0)));
        let _ = app.update(Message::ServiceDone(
            "search".into(),
            revision - 1,
            Ok(json!({"items":[{"id":"stale"}],"page":1,"total_pages":4})),
        ));
        assert!(app.remote.is_empty());

        // Observe the next request in the existing service queue while a detail request runs.
        let _ = app.update(Message::Service(json!({"action":"detail","id":"1"})));
        let items = (1..=50)
            .map(|id| json!({"id":id.to_string()}))
            .collect::<Vec<_>>();
        let _ = app.update(Message::ServiceDone(
            "search".into(),
            revision,
            Ok(json!({"items":items,"page":1,"total_pages":4})),
        ));

        assert_eq!(app.remote.len(), 50);
        let next = app.service_commands.front().unwrap();
        assert_eq!(next["page"], 2);
        assert_eq!(next["text"], "ocean");

        let _ = app.update(Message::ServiceDone(
            "detail".into(),
            revision,
            Ok(json!({})),
        ));
        let items = (50..=99)
            .map(|id| json!({"id":id.to_string()}))
            .collect::<Vec<_>>();
        let _ = app.update(Message::ServiceDone(
            "search".into(),
            revision,
            Ok(json!({"items":items,"page":2,"total_pages":4})),
        ));
        assert_eq!(app.remote.len(), 99);
        assert_eq!(app.remote[49]["id"], "50");
        assert_eq!(app.remote[50]["id"], "51");
        assert!(!app.service_busy, "two pages fill this viewport");

        let _ = app.update(Message::Navigate(Page::Library));
        let catalog = (1..=110)
            .map(|id| json!({"id":format!("local:{id}"),"title":id.to_string(),"kind":"image"}))
            .collect::<Vec<_>>();
        let _ = app.update(Message::Loaded(Ok(json!({"catalog":catalog}))));
        assert_eq!(
            app.preview_items().len(),
            96,
            "the unchanged viewport also sizes the library"
        );
    }

    #[test]
    fn discover_keeps_results_and_position_when_loading_more_is_retried() {
        let (mut app, _) = App::new(None);
        app.loading = false;
        let _ = app.update(Message::Navigate(Page::Discover));
        let revision = app.search_revision;
        let _ = app.update(Message::GridResized(gpui::Size::new(1440.0, 800.0)));
        let items = (1..=50)
            .map(|id| json!({"id":id.to_string()}))
            .collect::<Vec<_>>();
        let _ = app.update(Message::ServiceDone(
            "search".into(),
            revision,
            Ok(json!({"items":items,"page":1,"total_pages":2})),
        ));
        assert!(!app.service_busy);

        let _ = app.update(Message::GridScrolled(app.grid.row_stride() * 5.0));
        assert!(matches!(app.remote_load, RemoteLoad::Appending));
        let _ = app.update(Message::ServiceDone(
            "search".into(),
            revision,
            Err("offline".into()),
        ));
        let _ = app.update(Message::GridResized(gpui::Size::new(1810.0, 800.0)));
        assert_eq!(app.grid.visible_rows(app.grid_offset).start, 4);
        assert_eq!(app.remote.len(), 50);
        assert!(!app.service_busy);

        let offset = app.grid_offset;
        let _ = app.update(Message::RetryMore);
        assert!(matches!(app.remote_load, RemoteLoad::Appending));
        let _ = app.update(Message::ServiceDone(
            "search".into(),
            revision,
            Ok(json!({"items":[{"id":"51"}],"page":2,"total_pages":2})),
        ));
        assert_eq!(app.remote[50]["id"], "51");
        assert_eq!(app.grid_offset, offset);
        assert!(!app.service_busy);
    }
}

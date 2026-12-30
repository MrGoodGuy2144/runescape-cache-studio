//! The window.
mod act;
mod detail;
mod dress;
mod find;
mod kit;
mod map;
mod pad;
mod pair;
mod playlists;
mod spots;
mod users;
mod viewer;
mod pages;
pub mod shot;
mod stage;
mod street;
mod work;

use crate::audio::{Pcm, Player};
use crate::cache::{Cache, Groups, Kind, Row};
use crate::core::idx;
use crate::export::{Progress, Sound};
use crate::history::Report;
use crate::source::*;
use anyhow::{Result, anyhow};
use detail::Detail;
use eframe::egui::{self, Color32, CornerRadius, Key, Modifiers, RichText, Stroke, vec2};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use work::{Task, Thumbs, take};

pub const ACCENT: Color32 = Color32::from_rgb(222, 165, 60);

/// Gold for text, darker on a light background so that it stays readable.
fn accent(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode { ACCENT } else { Color32::from_rgb(150, 92, 0) }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Page {
    Home,
    Search,
    Favorites,
    /// The model viewer with a character to dress.
    Dress,
    Pair,
    Map,
    /// The Creator's Kit.
    Scenes,
    Anvil,
    Data(Kind),
    Transmogs,
    Models,
    Sprites,
    Textures,
    Interfaces,
    Music,
    Sounds,
    Files(u8),
    Compare,
    Export,
    Settings,
}
impl Page {
    pub fn title(self) -> &'static str {
        match self {
            Page::Home => "Overview",
            Page::Search => "Search everything",
            Page::Favorites => "Favorites",
            Page::Dress => "Model viewer",
            Page::Pair => "Side by side",
            Page::Map => "World map",
            Page::Scenes => "Scene maker",
            Page::Anvil => "Model anvil",
            Page::Data(k) => k.plural(),
            Page::Transmogs => "Transmogrifications",
            Page::Models => "3D models",
            Page::Sprites => "Sprites",
            Page::Textures => "Textures",
            Page::Interfaces => "Interfaces",
            Page::Music => "Music",
            Page::Sounds => "Sound effects",
            Page::Files(_) => "All files",
            Page::Compare => "What changed",
            Page::Export => "Export",
            Page::Settings => "Settings",
        }
    }
    fn single(self) -> &'static str {
        match self {
            Page::Data(Kind::Item) => "Item",
            Page::Data(Kind::Npc) => "NPC",
            Page::Data(Kind::Object) => "Object",
            Page::Data(Kind::Effect) => "Effect",
            Page::Data(Kind::Quest) => "Quest",
            Page::Data(Kind::Achievement) => "Achievement",
            Page::Data(Kind::Enum) => "Enum",
            Page::Data(Kind::Struct) => "Struct",
            Page::Data(Kind::Param) => "Parameter",
            Page::Transmogs => "Item",
            Page::Models => "Model",
            Page::Sprites => "Sprite",
            Page::Textures => "Texture",
            Page::Interfaces => "Interface",
            Page::Music => "Track",
            Page::Sounds => "Sound",
            _ => "File",
        }
    }
    /// Shown for things that have no name at all.
    pub(crate) fn nameless(self, id: u32) -> String {
        if self == Page::Map {
            let (x, y, level) = map::unpack(id);
            return if level == 0 { format!("{x}, {y}") } else { format!("{x}, {y}, floor {level}") };
        }
        format!("{} {id}", self.single())
    }
    fn is_list(self) -> bool {
        !matches!(self, Page::Home | Page::Search | Page::Favorites | Page::Dress | Page::Pair | Page::Map | Page::Scenes | Page::Anvil | Page::Compare | Page::Export | Page::Settings)
    }
    /// Every list the search looks through. Raw files have no names.
    pub(crate) fn lists() -> Vec<Page> {
        let media = [Page::Transmogs, Page::Music, Page::Sounds, Page::Models, Page::Sprites, Page::Textures, Page::Interfaces];
        Kind::ALL.into_iter().map(Page::Data).chain(media).collect()
    }
    /// What the list of this page shows.
    pub(crate) fn rows(self, c: &Cache) -> Result<Arc<Vec<Row>>> {
        // Game data is shared with the cache, not copied.
        Ok(match self {
            Page::Data(k) => c.list(k)?,
            Page::Transmogs => Arc::new(crate::transmog::rows(c)?),
            Page::Music => Arc::new(c.tracks()?),
            Page::Interfaces => Arc::new(crate::interface::rows(c)?),
            p => Arc::new(c.index_rows(p.index())?),
        })
    }
    /// Works with folders, which a browser does not have.
    fn desktop_only(self) -> bool {
        crate::sys::WEB && matches!(self, Page::Compare | Page::Export)
    }
    fn is_grid(self) -> bool {
        matches!(self, Page::Models | Page::Sprites | Page::Textures)
    }
    fn has_thumbs(self) -> bool {
        use Kind::*;
        self.is_grid() || matches!(self, Page::Transmogs | Page::Interfaces) || matches!(self, Page::Data(Item | Npc | Object | Effect | Quest | Achievement))
    }
    pub(crate) fn index(self) -> u8 {
        match self {
            Page::Data(k) => k.index(),
            Page::Models => idx::MODELS,
            Page::Sprites => idx::SPRITES,
            Page::Textures => idx::TEXTURES_DDS,
            Page::Interfaces => idx::INTERFACES,
            Page::Music => idx::MUSIC,
            Page::Sounds => idx::SOUNDS,
            Page::Files(i) => i,
            _ => 0,
        }
    }
    /// Name in the settings file; `parse` reads it back.
    pub(crate) fn key(self) -> String {
        match self {
            Page::Data(k) => k.key().into(),
            Page::Files(i) => format!("files:{i}"),
            p => format!("{p:?}").to_lowercase(),
        }
    }
    /// Page by the name used on the command line.
    pub fn parse(s: &str) -> Option<Page> {
        let all = [Page::Home, Page::Search, Page::Favorites, Page::Dress, Page::Transmogs, Page::Models, Page::Sprites, Page::Textures, Page::Interfaces, Page::Music, Page::Sounds, Page::Pair, Page::Map, Page::Scenes, Page::Anvil, Page::Compare, Page::Export, Page::Settings];
        let short = |p: &Page| format!("{p:?}").to_lowercase();
        if let Some(i) = s.strip_prefix("files:") {
            return Some(Page::Files(i.parse().ok()?));
        }
        all.into_iter().find(|p| short(p) == s).or_else(|| crate::cli::kind(s).ok().map(Page::Data))
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub cache: Option<PathBuf>,
    pub live: bool,
    pub download: bool,
    pub light: bool,
    pub zoom: f32,
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: bool,
    pub out: PathBuf,
    pub sound: String,
    /// Play animations by themselves.
    pub play: bool,
    /// Floor and sky of the 3D view.
    pub around: stage::Around,
    pub favorites: Favorites,
    pub playlists: Vec<playlists::Playlist>,
    /// The character of the model viewer, and outfits with a name.
    pub look: crate::outfit::Look,
    pub outfits: Vec<(String, Vec<u32>)>,
    /// Show the particles of models.
    pub particles: bool,
    /// Of the 3D view.
    pub quality: detail::Quality,
    /// Let the graphics card draw it.
    pub card: bool,
    /// Saved pictures.
    pub picture: crate::export::PictureLook,
    /// Saved moving pictures.
    pub gif: crate::export::GifLook,
    /// Save a snapshot after every update of the game.
    pub remember: bool,
    /// Look for new versions of this program.
    pub look_for_new: bool,
    /// Show the map of the RuneScape Wiki instead of our own.
    pub wiki_map: bool,
    pub street: street::StreetLook,
    /// The scene maker of the Creator's Kit.
    pub scene: kit::SceneLook,
    /// Running on the spot or over the ground.
    pub travel: crate::travel::Travel,
    pub pace: crate::travel::Pace,
}

/// Starred things: for each kind of page the numbers and their names.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct Favorites(BTreeMap<String, BTreeMap<u32, String>>);
impl Favorites {
    pub fn has(&self, kind: &str, id: u32) -> bool {
        self.0.get(kind).is_some_and(|m| m.contains_key(&id))
    }
    pub fn toggle(&mut self, kind: &str, id: u32, name: &str) {
        let m = self.0.entry(kind.into()).or_default();
        if m.remove(&id).is_none() {
            m.insert(id, name.into());
        }
        if m.is_empty() {
            self.0.remove(kind);
        }
    }
    pub fn ids(&self, kind: &str) -> Vec<u32> {
        self.0.get(kind).map(|m| m.keys().copied().collect()).unwrap_or_default()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
impl Default for Settings {
    fn default() -> Self {
        let out = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_default().join("RuneScape Export");
        Self { cache: None, live: false, download: true, light: false, zoom: 1.0, volume: 0.6, shuffle: false, repeat: false, out, sound: "ogg".into(), play: true, around: Default::default(), favorites: Default::default(), playlists: vec![], look: Default::default(), outfits: vec![], particles: true, quality: Default::default(), card: true, picture: Default::default(), gif: Default::default(), remember: true, look_for_new: true, wiki_map: false, street: Default::default(), scene: Default::default(), travel: Default::default(), pace: Default::default() }
    }
}
impl Settings {
    fn path() -> PathBuf {
        data_dir().join("settings.json")
    }
    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }
    fn load_from(path: &std::path::Path) -> Self {
        #[cfg(target_arch = "wasm32")]
        let (d, _) = (crate::sys::web::stored().unwrap_or_else(|| "{}".into()).into_bytes(), path);
        #[cfg(not(target_arch = "wasm32"))]
        let Ok(d) = std::fs::read(path) else { return Self::default() };
        let (s, whole) = Self::read(&d);
        if !whole && !crate::sys::WEB {
            // Nothing is lost for good: the file stays under another name.
            let old = path.with_file_name(format!("settings unreadable {}.json", crate::history::stamp()));
            if write_safely(&old, &d).is_ok() {
                let _ = serde_json::to_vec_pretty(&s).map_err(anyhow::Error::from).and_then(|d| write_safely(path, &d));
            }
        }
        s
    }
    /// The settings of a file, and whether all of them could be read. One from a newer version or
    /// a damaged one costs only what is wrong in it, not the favorites and playlists as well.
    fn read(d: &[u8]) -> (Self, bool) {
        if let Ok(s) = serde_json::from_slice(d) {
            return (s, true);
        }
        let mut good = serde_json::Map::new();
        if let Ok(serde_json::Value::Object(all)) = serde_json::from_slice(d) {
            for (k, v) in all {
                let one = serde_json::Value::Object([(k.clone(), v.clone())].into_iter().collect());
                if serde_json::from_value::<Self>(one).is_ok() {
                    good.insert(k, v);
                }
            }
        }
        (serde_json::from_value(serde_json::Value::Object(good)).unwrap_or_default(), false)
    }
    fn sound(&self) -> Sound {
        Sound::ALL.into_iter().find(|s| s.ext() == self.sound).unwrap_or(Sound::Ogg)
    }
}

/// Order of a list.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
enum Order {
    #[default]
    Number,
    Highest,
    Lowest,
}
impl Order {
    const ALL: [(Order, &str); 3] = [(Order::Number, "Number"), (Order::Highest, "RuneScore, highest first"), (Order::Lowest, "RuneScore, lowest first")];
    /// Equal ones keep the order of their numbers; those without a score come last.
    fn sort(self, shown: &mut [u32], rows: &[Row]) {
        let score = |i: &u32| rows[*i as usize].score;
        match self {
            Order::Number => {}
            Order::Highest => shown.sort_by_key(|i| std::cmp::Reverse(score(i))),
            Order::Lowest => shown.sort_by_key(|i| (score(i).is_none(), score(i))),
        }
    }
}

#[derive(Default)]
struct List {
    task: Option<Task<Result<(Arc<Vec<Row>>, Groups)>>>,
    groups: Groups,
    /// Chosen category of each group.
    picked: BTreeMap<&'static str, String>,
    find_group: String,
    rows: Option<Result<Arc<Vec<Row>>>>,
    find: String,
    /// Filter the visible rows were made for, and their positions.
    applied: Option<(String, bool, BTreeMap<&'static str, String>, Option<Vec<u32>>, Order, Option<Vec<u32>>)>,
    only_favorites: bool,
    order: Order,
    /// Scroll back to the start.
    to_top: bool,
    shown: Vec<u32>,
    hide_missing: bool,
    selected: Option<u32>,
    /// Scroll the selected row into view.
    jump: bool,
}

/// What a folder is chosen for.
#[derive(Clone, Copy, PartialEq)]
enum Folder {
    Cache,
    /// To compare with.
    Old,
    Export,
}
struct Job {
    title: String,
    progress: Arc<Progress>,
    is_export: bool,
    /// The part it is at, and since when.
    part: (String, crate::sys::Instant),
}
/// A single file on its way to the disk.
struct Saving {
    name: String,
    progress: Arc<Progress>,
    /// When a place was chosen and the work began.
    since: Arc<std::sync::OnceLock<crate::sys::Instant>>,
}
/// A bar with the share that is done, and how long the rest will take.
fn bar(ui: &mut egui::Ui, done: usize, total: usize, unit: &str, since: crate::sys::Instant) {
    let (k, spent) = (done as f32 / total.max(1) as f32, since.elapsed().as_secs_f32());
    let mut text = format!("{:.0} %   {done} of {total}{unit}", (k * 100.0).floor());
    // The first moments say little.
    if done < total && spent > 1.5 && k > 0.02 {
        text += &match (spent / k - spent).ceil() as u32 {
            s @ 0..=90 => format!("   about {s} s left"),
            s => format!("   about {} min left", s.div_ceil(60)),
        };
    }
    // Otherwise the empty part looks like the background.
    ui.visuals_mut().extreme_bg_color = ui.visuals().widgets.inactive.weak_bg_fill;
    ui.add(egui::ProgressBar::new(k).desired_width(ui.available_width()).text(text).fill(ACCENT.gamma_multiply(0.6)));
}

/// Index, number of files on this computer (once counted) and number of files that exist.
type IndexInfo = Vec<(u8, Option<usize>, usize)>;

pub struct App {
    ctx: egui::Context,
    /// Nothing when there is none that can draw the 3D view.
    card: Option<Arc<crate::gpu::Gpu>>,
    settings: Settings,
    saved: Settings,
    persist: bool,
    found: Vec<PathBuf>,
    live: Arc<LiveSource>,
    cache: Option<Arc<Cache>>,
    cache_error: Option<String>,
    opening: Option<Task<Result<Cache>>>,
    info: Option<Result<IndexInfo>>,
    info_task: Option<Task<Result<IndexInfo>>>,
    count_task: Option<Task<Result<IndexInfo>>>,
    page: Page,
    back: Vec<(Page, Option<u32>)>,
    forward: Vec<(Page, Option<u32>)>,
    lists: HashMap<Page, List>,
    detail: Option<Detail>,
    /// Only the selected thing, without the list.
    large: bool,
    thumbs: Option<Thumbs>,
    focus_find: bool,
    /// Only the map on the whole screen, and whether the window has got there.
    full: Option<bool>,
    message: Option<(String, bool, f64)>,
    // music
    player: Player,
    now: Option<(Page, u32, String)>,
    loading: Option<Task<Result<Pcm>>>,
    pub playlist_seed: u64,
    // tools
    job: Option<Job>,
    job_task: Option<Task<Result<PathBuf>>>,
    save_task: Option<Task<Result<Option<PathBuf>>>>,
    saving: Option<Saving>,
    folder_task: Option<(Folder, Task<Option<PathBuf>>)>,
    old: Option<PathBuf>,
    snaps: Vec<PathBuf>,
    snap_task: Option<Task<Result<PathBuf>>>,
    report: Option<Result<Report>>,
    report_task: Option<Task<Result<Report>>>,
    report_find: String,
    /// The only kind shown.
    report_kind: Option<Page>,
    /// The newest snapshot from before the last update of the game.
    before: Option<PathBuf>,
    before_task: Option<Task<Result<Option<PathBuf>>>>,
    users: users::Users,
    spots: spots::Spots,
    pair: pair::Pair,
    map: map::MapView,
    kit: kit::Kit,
    pad: pad::Pad,
    /// The chosen list of music, and the one that is playing.
    playlist: Option<usize>,
    now_playlist: Option<usize>,
    /// A newer version of this program.
    newer: Option<String>,
    newer_task: Option<Task<Result<Option<String>>>>,
    export: pages::ExportForm,
    stage: stage::Stage,
    search: find::Search,
    dress: dress::Dress,
}

fn style(ctx: &egui::Context, light: bool) {
    let mut v = if light { egui::Visuals::light() } else { egui::Visuals::dark() };
    let c = |a: u8, b: u8, c: u8| Color32::from_rgb(a, b, c);
    if light {
        v.panel_fill = c(246, 244, 240);
        v.extreme_bg_color = c(255, 255, 255);
        v.faint_bg_color = c(238, 235, 229);
        v.window_fill = c(250, 249, 246);
        v.selection.bg_fill = c(240, 214, 160);
        v.selection.stroke = Stroke::new(1.0, c(60, 40, 0));
        v.weak_text_color = Some(c(105, 102, 96));
    } else {
        v.panel_fill = c(24, 26, 31);
        v.extreme_bg_color = c(15, 17, 20);
        v.faint_bg_color = c(30, 33, 39);
        v.window_fill = c(30, 33, 39);
        v.selection.bg_fill = c(92, 68, 24);
        v.selection.stroke = Stroke::new(1.0, c(255, 236, 200));
        v.override_text_color = Some(c(222, 222, 226));
        v.widgets.inactive.weak_bg_fill = c(42, 46, 54);
        v.widgets.inactive.bg_fill = c(42, 46, 54);
        v.widgets.hovered.weak_bg_fill = c(56, 61, 71);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, c(42, 45, 52));
    }
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open, &mut v.widgets.noninteractive] {
        w.corner_radius = CornerRadius::same(6);
    }
    v.hyperlink_color = ACCENT;
    ctx.set_theme(if light { egui::Theme::Light } else { egui::Theme::Dark });
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(10.0, 5.0);
        s.spacing.interact_size.y = 26.0;
        s.interaction.selectable_labels = false;
        for (t, f) in s.text_styles.iter_mut() {
            f.size = match t {
                egui::TextStyle::Heading => 20.0,
                egui::TextStyle::Small => 11.5,
                egui::TextStyle::Monospace => 13.0,
                _ => 14.0,
            };
        }
    });
}

#[cfg(target_arch = "wasm32")]
impl App {
    pub fn on_the_web(ctx: &egui::Context, gl: &eframe::glow::Context) -> Self {
        let mut s = Settings::load();
        (s.live, s.cache) = (false, None);
        let mut app = Self::new(ctx, s, true);
        app.card = crate::gpu::Gpu::new(gl).map(Arc::new);
        app
    }
    pub fn controller(&self, axes: [f32; 6], held: u32, pressed: u32, sony: bool) {
        self.pad.from_page(&self.ctx, axes, held, pressed, sony);
    }
    /// Another folder is open now.
    pub fn picked(&mut self) {
        self.found = find_caches();
        (self.settings.live, self.settings.cache) = (false, None);
        self.open_cache();
    }
}
impl App {
    pub fn new(ctx: &egui::Context, mut settings: Settings, persist: bool) -> Self {
        settings.around.renew();
        style(ctx, settings.light);
        let mut a = Self {
            ctx: ctx.clone(),
            card: None,
            saved: settings.clone(),
            persist,
            found: find_caches(),
            live: Arc::new(LiveSource::new(data_dir().join("downloads"))),
            cache: None,
            cache_error: None,
            opening: None,
            info: None,
            info_task: None,
            count_task: None,
            page: Page::Home,
            back: vec![],
            forward: vec![],
            lists: HashMap::new(),
            detail: None,
            large: false,
            thumbs: None,
            focus_find: false,
            full: None,
            message: None,
            player: Player::default(),
            now: None,
            loading: None,
            playlist_seed: 0x9e37_79b9_7f4a_7c15 ^ crate::sys::pid() as u64,
            job: None,
            job_task: None,
            save_task: None,
            saving: None,
            folder_task: None,
            old: None,
            snaps: crate::history::snapshots(&data_dir().join("snapshots")),
            snap_task: None,
            report: None,
            report_task: None,
            report_find: String::new(),
            report_kind: None,
            before: None,
            before_task: None,
            users: Default::default(),
            spots: Default::default(),
            pair: Default::default(),
            map: Default::default(),
            kit: Default::default(),
            playlist: None,
            now_playlist: None,
            newer: None,
            newer_task: None,
            export: Default::default(),
            stage: Default::default(),
            search: Default::default(),
            dress: Default::default(),
            pad: Default::default(),
            settings,
        };
        a.player.set_volume(a.settings.volume);
        a.kit.scene.look = a.settings.scene.clone();
        a.open_cache();
        if a.persist && a.settings.look_for_new {
            a.newer_task = Some(Task::new(&a.ctx, crate::update::newer));
        }
        a
    }

    fn open_cache(&mut self) {
        let dir = self.settings.cache.clone().filter(|d| d.is_dir()).or_else(|| self.found.first().cloned());
        self.cache = None;
        self.cache_error = None;
        self.info = None;
        self.info_task = None;
        self.count_task = None;
        self.lists.clear();
        self.search.reset();
        self.users.reset();
        self.spots.reset();
        self.pair = Default::default();
        crate::world::forget(&self.ctx, std::mem::take(&mut self.map));
        self.dress = Default::default();
        self.kit.other_cache();
        self.detail = None;
        self.thumbs = None;
        self.report = None;
        self.report_task = None;
        self.report_kind = None;
        self.before = None;
        self.before_task = None;
        self.back.clear();
        self.forward.clear();
        let (live, use_live) = (self.live.clone(), self.settings.live);
        if !use_live && dir.is_none() {
            self.cache_error = Some("No RuneScape cache was found on this computer.".into());
            return;
        }
        self.opening = Some(Task::new(&self.ctx, move || {
            if use_live {
                live.indexes()?;
                return Ok(Cache::new(live, None));
            }
            Ok(Cache::new(open_dir(&dir.unwrap())?, Some(live)))
        }));
    }

    /// Saves a snapshot if the game was updated, in the background.
    fn remember(&mut self, c: &Arc<Cache>, root: PathBuf) {
        let src = c.src.clone();
        // A snapshot that is looked at needs no snapshot.
        if self.settings.cache.as_ref().is_none_or(|d| !crate::history::Snapshot::is_one(d)) {
            self.before_task = Some(Task::new(&self.ctx, move || crate::history::remember(&*src, &root)));
        }
    }
    /// The map or street view alone on the whole screen, or back to normal.
    fn fill_screen(&mut self, on: bool) {
        if on == self.full.is_some() {
            return;
        }
        self.full = on.then_some(false);
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
        if on {
            self.say("Esc or F11 leaves full screen, H hides or shows the HUD", false);
        }
    }
    /// Keys and buttons of the map that also work without its bar.
    fn map_keys(&mut self, ctx: &egui::Context, typing: bool) {
        // A world nobody looks at is kept for a minute, but not with other settings.
        let now = ctx.input(|i| i.time);
        if let Some((_, since)) = &mut self.map.rest {
            *since = since.min(now);
            if now - *since > 60.0 || self.page == Page::Settings {
                crate::world::forget(ctx, self.map.rest.take());
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs(61));
            }
        }
        if self.page != Page::Map {
            self.fill_screen(false);
            return;
        }
        // The window can also be made small by other means.
        match (self.full, ctx.input(|i| i.viewport().fullscreen)) {
            (Some(false), Some(true)) => self.full = Some(true),
            (Some(true), Some(false)) => self.full = None,
            _ => {}
        }
        let (mut full, mut hud, mut leave) = (self.pad.now.hit(gilrs::Button::Start), self.pad.now.hit(gilrs::Button::Select), false);
        let used = self.map.drop || self.map.menu.is_some() || self.map.street.as_ref().is_some_and(|s| s.asks());
        ctx.input_mut(|i| {
            full |= i.consume_key(Modifiers::NONE, Key::F11);
            hud |= !typing && i.consume_key(Modifiers::NONE, Key::H);
            leave = self.full.is_some() && !used && !typing && i.consume_key(Modifiers::NONE, Key::Escape);
        });
        if full || leave {
            self.fill_screen(self.full.is_none() && !leave);
        }
        if hud {
            self.settings.street.hud ^= true;
            self.message = None;
            if !self.settings.street.hud {
                let by = if self.pad.on { self.pad.now.name(gilrs::Button::Select) } else { "H" };
                self.say(format!("The HUD is hidden. {by} shows it again"), false);
            }
        }
    }

    fn say(&mut self, text: impl Into<String>, error: bool) {
        self.message = Some((text.into(), error, self.ctx.input(|i| i.time)));
    }

    fn go(&mut self, page: Page, id: Option<u32>) {
        let from = (self.page, self.selected());
        if from != (page, id) {
            self.back.push(from);
            self.forward.clear();
        }
        self.show(page, id);
    }
    fn selected(&self) -> Option<u32> {
        self.lists.get(&self.page).and_then(|l| l.selected)
    }
    fn show(&mut self, page: Page, id: Option<u32>) {
        self.page = page;
        if let Some(id) = id {
            let l = self.lists.entry(page).or_default();
            l.selected = Some(id);
            l.jump = true;
            // Make sure the target is not hidden by an old search.
            if let Some(Ok(r)) = &l.rows {
                let visible = l.shown.iter().any(|i| r[*i as usize].id == id);
                if !visible {
                    l.find.clear();
                    l.hide_missing = false;
                    l.picked.clear();
                    l.only_favorites = false;
                    if page == Page::Music {
                        self.playlist = None;
                    }
                }
            }
        }
    }
    /// Something clicked in the list of this page. Like a page of a browser it can be gone back to;
    /// moving through the list with the arrow keys would only fill the history.
    fn pick(&mut self, id: u32) {
        if let Some(old) = self.selected().filter(|o| *o != id) {
            self.back.push((self.page, Some(old)));
            self.forward.clear();
        }
        self.lists.entry(self.page).or_default().selected = Some(id);
    }
    /// Through the history, by one or more steps at once.
    fn step(&mut self, back: bool, steps: usize) {
        let mut at = (self.page, self.selected());
        let (from, to) = if back { (&mut self.back, &mut self.forward) } else { (&mut self.forward, &mut self.back) };
        let steps = steps.min(from.len());
        for next in from.drain(from.len() - steps..).rev() {
            to.push(std::mem::replace(&mut at, next));
        }
        if steps > 0 {
            self.show(at.0, at.1);
        }
    }

    /// True while anything is still loading (used by the off-screen pictures).
    pub fn busy(&self) -> bool {
        self.opening.is_some()
            || self.info_task.is_some()
            || self.count_task.is_some()
            || self.report_task.is_some()
            || self.before_task.is_some()
            || self.lists.values().any(|l| l.task.is_some())
            || self.stage.busy()
            || self.search.busy()
            || self.users.busy()
            || self.spots.busy()
            || self.pair.busy()
            || self.map.busy()
            || self.kit.busy()
            || self.dress.busy()
            || self.detail.as_ref().is_some_and(|d| d.busy())
            || self.thumbs.as_ref().is_some_and(|t| t.busy())
    }

    fn update(&mut self) {
        let ctx = self.ctx.clone();
        if let Some(r) = take(&mut self.opening) {
            match r {
                Ok(c) => {
                    c.download.store(self.settings.download, Relaxed);
                    let c = Arc::new(c);
                    self.thumbs = Some(work::thumbs(&ctx, c.clone()));
                    self.stage = Default::default();
                    self.cache = Some(c.clone());
                    if self.persist && !crate::sys::WEB && self.settings.remember && !self.settings.live {
                        self.remember(&c, data_dir().join("snapshots"));
                    }
                    self.info_task = Some(Task::new(&ctx, move || {
                        let mut v = vec![];
                        for i in c.src.indexes()? {
                            // An index can be empty or damaged without spoiling the rest.
                            if let Ok(t) = c.table(i) {
                                v.push((i, None, t.files.len()));
                            }
                        }
                        Ok(v)
                    }));
                }
                Err(e) => self.cache_error = Some(format!("{e:#}")),
            }
        }
        if let Some(r) = take(&mut self.info_task) {
            // Counting reads a lot from the disk the first time, so the list is shown before that.
            if let (Ok(v), Some(c)) = (&r, self.cache.clone()) {
                if v.iter().any(|x| x.1.is_none()) {
                    let mut v = v.clone();
                    self.count_task = Some(Task::new(&ctx, move || {
                        for (i, have, all) in &mut v {
                            let Ok(t) = c.table(*i) else {
                                *have = Some(0);
                                continue;
                            };
                            *have = Some(c.src.present(*i).ok().flatten().map_or(*all, |p| t.files.keys().filter(|k| p.contains(k)).count()));
                        }
                        Ok(v)
                    }));
                }
            }
            self.info = Some(r);
        }
        self.kit_arrivals();
        self.scene_files(&ctx);
        if let Some(Ok(r)) = take(&mut self.count_task) {
            self.info = Some(Ok(r));
        }
        if let Some(t) = &mut self.thumbs {
            t.update(&ctx);
        }
        for l in self.lists.values_mut() {
            if let Some(r) = take(&mut l.task) {
                l.rows = Some(r.map(|(rows, groups)| {
                    l.groups = groups;
                    rows
                }));
                l.applied = None;
            }
        }
        // Keep the detail side in step with the selection.
        if let (Some(c), true) = (&self.cache, self.page.is_list()) {
            match self.lists.get(&self.page).and_then(|l| l.selected) {
                Some(id) if self.detail.as_ref().is_none_or(|d| (d.page, d.id) != (self.page, id)) => {
                    self.detail = Some(Detail::new(&ctx, c.clone(), self.page, id, self.settings.play));
                }
                None => self.detail = None,
                _ => {}
            }
        }
        if let Some(v) = &mut self.dress.view {
            v.update(&ctx);
        }
        if let Some(d) = &mut self.detail {
            d.update(&ctx);
            if let (Some(c), true) = (&self.cache, d.viewer.shown.is_some()) {
                self.stage.update(&ctx, c, &self.settings.around);
            }
        }
        if let Some(r) = take(&mut self.loading) {
            match r.and_then(|p| self.player.play(Arc::new(p))) {
                Ok(()) => {}
                Err(e) => {
                    self.now = None;
                    self.say(format!("Cannot play this: {e:#}"), true);
                }
            }
        }
        if let Err(e) = self.player.mend() {
            self.say(format!("The sound stopped: {e:#}"), true);
        }
        if self.player.take_ended() && self.now.as_ref().is_some_and(|n| n.0 == Page::Music) {
            if self.settings.repeat { self.player.set_playing(true).ok(); } else { self.skip(1) }
        }
        if let Some(r) = take(&mut self.job_task) {
            if let Some(j) = &self.job {
                j.progress.finished.store(true, Relaxed);
                *j.progress.result.lock().unwrap() = Some(r);
            }
        }
        if let Some(r) = take(&mut self.save_task) {
            let stopped = self.saving.take().is_some_and(|s| s.progress.cancel.load(Relaxed));
            match r {
                Err(_) if stopped => self.say("Stopped, nothing was saved", false),
                Ok(Some(p)) => self.say(format!("Saved {}", p.display()), false),
                Ok(None) => {}
                Err(e) => self.say(format!("Not saved: {e:#}"), true),
            }
        }
        if let Some((to, t)) = &self.folder_task {
            if let Some(r) = t.poll() {
                let to = *to;
                self.folder_task = None;
                match (r.ok().flatten(), to) {
                    (Some(p), Folder::Cache) => match open_dir(&p) {
                        Ok(_) => {
                            self.settings.cache = Some(p);
                            self.settings.live = false;
                            self.open_cache();
                        }
                        Err(e) => self.say(format!("{e:#}"), true),
                    },
                    (Some(p), Folder::Old) => self.old = Some(p),
                    (Some(p), Folder::Export) => self.settings.out = p,
                    _ => {}
                }
            }
        }
        if let Some(r) = take(&mut self.snap_task) {
            self.snaps = crate::history::snapshots(&data_dir().join("snapshots"));
            match r {
                Ok(p) => self.say(format!("Snapshot {} saved", p.file_name().unwrap_or_default().to_string_lossy()), false),
                Err(e) => self.say(format!("Snapshot failed: {e:#}"), true),
            }
        }
        if let Some(r) = take(&mut self.report_task) {
            self.report = Some(r);
        }
        if let Some(r) = take(&mut self.before_task) {
            self.snaps = crate::history::snapshots(&data_dir().join("snapshots"));
            match r {
                Ok(p) => self.before = p,
                Err(e) => self.say(format!("The state of the game could not be saved: {e:#}"), true),
            }
        }
        // Without a connection there is simply nothing to tell.
        if let Some(Ok(v)) = take(&mut self.newer_task) {
            self.newer = v;
        }
        if self.settings.scene != self.kit.scene.look {
            self.settings.scene = self.kit.scene.look.clone();
        }
        if self.persist && self.settings != self.saved && !ctx.input(|i| i.pointer.any_down()) {
            self.saved = self.settings.clone();
            #[cfg(target_arch = "wasm32")]
            if let Ok(s) = serde_json::to_string(&self.settings) {
                crate::sys::web::store(&s);
            }
            #[cfg(not(target_arch = "wasm32"))]
            if let Err(e) = serde_json::to_vec_pretty(&self.settings).map_err(anyhow::Error::from).and_then(|d| write_safely(&Settings::path(), &d)) {
                self.say(format!("Settings could not be saved: {e:#}"), true);
            }
        }
    }

    // ---------------------------------------------------------------- music

    fn play(&mut self, page: Page, id: u32, title: String) {
        let Some(c) = self.cache.clone() else { return };
        self.now = Some((page, id, title));
        let _ = self.player.set_playing(false);
        self.loading = Some(Task::new(&self.ctx, move || c.sound(page.index(), id)));
    }
    /// Next (1) or previous (-1) track of the list as it is shown.
    fn skip(&mut self, by: i64) {
        let Some((page, id, _)) = self.now.clone() else { return };
        let Some(List { rows: Some(Ok(rows)), shown, .. }) = self.lists.get(&page) else { return };
        // A playlist goes on, whatever the page shows meanwhile.
        let own: Option<Vec<u32>> = self.now_playlist.and_then(|p| self.settings.playlists.get(p)).map(|p| {
            let at: HashMap<u32, u32> = rows.iter().enumerate().map(|(i, r)| (r.id, i as u32)).collect();
            p.tracks.iter().filter_map(|t| at.get(t).copied()).collect()
        });
        let shown = own.as_ref().unwrap_or(shown);
        if shown.is_empty() {
            return;
        }
        let n = shown.len() as i64;
        let at = shown.iter().position(|i| rows[*i as usize].id == id);
        let next = if self.settings.shuffle {
            // xorshift is random enough for this
            let s = &mut self.playlist_seed;
            *s ^= *s << 13;
            *s ^= *s >> 7;
            *s ^= *s << 17;
            (*s % n as u64) as i64
        } else {
            at.map_or(0, |a| (a as i64 + by).rem_euclid(n))
        };
        let r = &rows[shown[next as usize] as usize];
        let (id, t) = (r.id, r.title().to_string());
        self.play(page, id, t);
    }

    fn save_file(&mut self, name: String, make: impl FnOnce(&Progress) -> Result<Vec<u8>> + Send + 'static) {
        if !self.persist {
            return self.say(format!("Would save {name}"), false); // tests must not open dialogs
        }
        if let Some(s) = self.saving.as_ref().filter(|s| s.since.get().is_some() && self.save_task.is_some()) {
            return self.say(format!("Still saving {}, please wait or stop it", s.name), true);
        }
        let (progress, since) = (Arc::new(Progress::default()), Arc::new(std::sync::OnceLock::new()));
        self.saving = Some(Saving { name: name.clone(), progress: progress.clone(), since: since.clone() });
        self.save_task = Some(work::dialog(&self.ctx, move || {
            let Some(path) = crate::sys::dialog::save(&name, None) else { return Ok(None) };
            since.get_or_init(crate::sys::Instant::now);
            let data = make(&progress)?;
            if progress.cancel.load(Relaxed) {
                return Err(anyhow!("stopped"));
            }
            crate::sys::save(&path, &data)?;
            Ok(Some(path))
        }));
    }
    fn start_job(&mut self, title: String, steps: Vec<crate::export::Step>, dir: PathBuf) {
        let Some(c) = &self.cache else { return };
        // A separate view on the same source, so its download setting is its own.
        let c = Cache::new(c.src.clone(), c.live.clone());
        c.download.store(self.export.download, Relaxed);
        let p = Arc::new(Progress::default());
        let q = p.clone();
        self.job = Some(Job { title, progress: p, is_export: true, part: (String::new(), crate::sys::Instant::now()) });
        self.job_task = Some(Task::new(&self.ctx, move || crate::export::run_all(&c, steps, &dir, &q)));
    }

    // --------------------------------------------------------------- frames

    pub fn frame(&mut self, ui: &mut egui::Ui) {
        self.update();
        let ctx = self.ctx.clone();
        ctx.set_zoom_factor(self.settings.zoom);
        detail::set_card(&ctx, self.card.clone().filter(|_| self.settings.card));
        if ctx.input(|i| i.viewport().close_requested()) {
            self.scene_leave();
        }
        let walks = matches!(self.page, Page::Map | Page::Scenes);
        if walks && self.persist && !crate::sys::WEB {
            self.pad.start(&ctx);
        }
        self.pad.read(&ctx, walks);
        if self.page != Page::Map && self.pad.now.hit(gilrs::Button::East) {
            self.step(true, 1);
            // Used up, or the map would take it as well.
            self.pad.now.pressed.clear();
        }
        let typing = ctx.memory(|m| m.focused().is_some());
        let (mut back, mut fwd, mut space, mut search) = (false, false, false, false);
        ctx.input_mut(|i| {
            // First, because the shorter one also matches with Shift held.
            search = i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::F);
            self.focus_find |= i.consume_key(Modifiers::COMMAND, Key::F);
            back = i.consume_key(Modifiers::ALT, Key::ArrowLeft) || i.pointer.button_pressed(egui::PointerButton::Extra1);
            fwd = i.consume_key(Modifiers::ALT, Key::ArrowRight) || i.pointer.button_pressed(egui::PointerButton::Extra2);
            // The timeline has its own use for it.
            space = !typing && self.page != Page::Scenes && i.consume_key(Modifiers::NONE, Key::Space);
        });
        if search {
            self.go(Page::Search, None);
            self.focus_find = true;
        }
        if back { self.step(true, 1) }
        if fwd { self.step(false, 1) }
        // While the next track is read, the one before must not start again.
        if space && self.now.is_some() && self.loading.is_none() {
            let on = !self.player.playing();
            let _ = self.player.set_playing(on);
        }
        self.map_keys(&ctx, typing);
        if crate::gpu::street::littered() {
            let c = ctx.clone();
            let callback = eframe::egui_glow::CallbackFn::new(move |_, painter| {
                crate::gpu::street::sweep(painter.gl(), std::time::Duration::from_millis(3));
                if crate::gpu::street::littered() {
                    c.request_repaint();
                } else {
                    // The driver had copies as well.
                    crate::sys::thread::spawn(crate::world::give_back);
                }
            });
            ctx.layer_painter(egui::LayerId::background()).add(egui::PaintCallback { rect: ctx.content_rect(), callback: std::sync::Arc::new(callback) });
        }
        if self.full.is_none() {
            self.nav(ui);
            self.bottom(ui);
        }
        let fill = ui.visuals().panel_fill;
        let margin = if self.full.is_some() { 0.0 } else { 14.0 };
        egui::CentralPanel::default().frame(egui::Frame::new().fill(fill).inner_margin(margin)).show(ui, |ui| self.content(ui));
        self.toast(&ctx);
    }

    fn nav(&mut self, ui: &mut egui::Ui) {
        let fill = ui.visuals().extreme_bg_color;
        egui::Panel::left("nav").exact_size(178.0).resizable(false).frame(egui::Frame::new().fill(fill).inner_margin(10.0)).show(ui, |ui| {
            ui.add_space(4.0);
            ui.label(RichText::new("RuneScape").size(19.0).strong().color(accent(ui)));
            ui.label(RichText::new("Cache Studio").size(13.0).weak());
            ui.add_space(8.0);
            egui::Panel::bottom("project").resizable(false).show_separator_line(false).frame(egui::Frame::new().inner_margin(egui::Margin { left: 10, top: 6, ..Default::default() })).show(ui, |ui| {
                ui.hyperlink_to("GitHub page", crate::update::HOME).on_hover_text(crate::update::HOME);
            });
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                let files = Page::Files(match self.page { Page::Files(i) => i, _ => 2 });
                let groups: [(&str, Vec<Page>); 5] = [
                    ("", vec![Page::Home, Page::Search, Page::Favorites, Page::Dress, Page::Pair, Page::Map]),
                    ("CREATOR'S KIT", vec![Page::Scenes, Page::Anvil]),
                    ("GAME DATA", Kind::ALL.map(Page::Data).to_vec()),
                    ("MEDIA", vec![Page::Transmogs, Page::Music, Page::Sounds, Page::Models, Page::Sprites, Page::Textures, Page::Interfaces]),
                    ("TOOLS", vec![files, Page::Compare, Page::Export, Page::Settings]),
                ];
                for (name, list) in groups {
                    if !name.is_empty() {
                        ui.add_space(7.0);
                        ui.label(RichText::new(name).size(10.5).weak());
                    }
                    for p in list {
                        let on = p == self.page;
                        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 23.0), egui::Sense::click());
                        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, p.title()));
                        let v = ui.visuals();
                        if on {
                            ui.painter().rect_filled(r, 6.0, v.selection.bg_fill);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(r, 6.0, v.widgets.hovered.weak_bg_fill);
                        }
                        let col = if on { v.selection.stroke.color } else { v.text_color() };
                        ui.painter().text(r.left_center() + vec2(10.0, 0.0), egui::Align2::LEFT_CENTER, p.title(), egui::FontId::proportional(14.0), col);
                        if resp.clicked() && !on {
                            let id = self.lists.get(&p).and_then(|l| l.selected);
                            self.go(p, id);
                            self.focus_find |= p == Page::Search;
                        }
                    }
                }
            });
        });
    }

    fn bottom(&mut self, ui: &mut egui::Ui) {
        let frame = egui::Frame::new().fill(ui.visuals().extreme_bg_color).inner_margin(egui::Margin::symmetric(14, 8));
        if self.saving.is_some() {
            self.ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if let Some(s) = &self.saving
            && let Some(since) = s.since.get().filter(|t| t.elapsed().as_millis() > 300)
        {
            egui::Panel::bottom("saving").resizable(false).frame(frame).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let stop = s.progress.cancel.load(Relaxed);
                    if ui.add_enabled(!stop, egui::Button::new("Stop")).clicked() {
                        s.progress.cancel.store(true, Relaxed);
                    }
                    ui.label(if stop { "Stopping...".into() } else { format!("Saving {}", s.name) });
                    match s.progress.total.load(Relaxed) {
                        0 => drop(ui.spinner()),
                        n => bar(ui, s.progress.done.load(Relaxed), n, " frames", *since),
                    }
                    if self.page != Page::Scenes && self.kit.scene.filming() {
                        ui.label(RichText::new("The film goes on when the scene maker is open").weak());
                    }
                });
            });
        }
        if let Some((title, p, export)) = self.job.as_ref().map(|j| (j.title.clone(), j.progress.clone(), j.is_export)) {
            egui::Panel::bottom("job").resizable(false).frame(frame).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (done, total) = (p.done.load(Relaxed), p.total.load(Relaxed));
                    if p.finished.load(Relaxed) {
                        let res = p.result.lock().unwrap();
                        let bad = p.errors.lock().unwrap();
                        let missing = p.missing.load(Relaxed);
                        let mut close = ui.button("Close").clicked();
                        match res.as_ref() {
                            Some(Ok(path)) => {
                                if export && ui.button("Open folder").clicked() {
                                    work::open_folder(path);
                                    close = true;
                                }
                                let mut t = format!("{title}: finished");
                                if missing > 0 {
                                    t += &format!(", {missing} not in this cache");
                                }
                                if !bad.is_empty() {
                                    t += &format!(", {} failed", bad.len());
                                }
                                ui.label(t).on_hover_text(bad.iter().take(20).cloned().collect::<Vec<_>>().join("\n"));
                            }
                            Some(Err(e)) => {
                                ui.colored_label(ui.visuals().error_fg_color, format!("{title}: {e:#}"));
                            }
                            None => {}
                        }
                        drop((res, bad));
                        if close {
                            self.job = None;
                        }
                    } else {
                        if ui.button("Stop").clicked() {
                            p.cancel.store(true, Relaxed);
                        }
                        let step = p.step.lock().unwrap().clone();
                        let mut since = crate::sys::Instant::now();
                        if let Some(j) = &mut self.job {
                            if j.part.0 != step {
                                j.part = (step.clone(), since);
                            }
                            since = j.part.1;
                        }
                        ui.label(if step.is_empty() { title } else { format!("{title}: {step}") });
                        if total > 1 {
                            bar(ui, done, total, "", since);
                        } else {
                            ui.spinner();
                        }
                        self.ctx.request_repaint_after(std::time::Duration::from_millis(200));
                    }
                });
            });
        }
        let Some((page, id, title)) = self.now.clone() else { return };
        egui::Panel::bottom("player").resizable(false).frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| {
                let list = page == Page::Music;
                if list && ui.button("⏮").on_hover_text("Previous").clicked() {
                    self.skip(-1);
                }
                let playing = self.player.playing();
                if self.loading.is_some() {
                    ui.add_sized(vec2(36.0, 26.0), egui::Spinner::new());
                } else if ui.add_sized(vec2(36.0, 26.0), egui::Button::new(if playing { "⏸" } else { "▶" })).on_hover_text("Play or pause (space)").clicked() {
                    if let Err(e) = self.player.set_playing(!playing) {
                        self.say(format!("{e:#}"), true);
                    }
                }
                if list {
                    if ui.button("⏭").on_hover_text("Next").clicked() {
                        self.skip(1);
                    }
                    ui.toggle_value(&mut self.settings.shuffle, "🔀").on_hover_text("Random order");
                    ui.toggle_value(&mut self.settings.repeat, "🔁").on_hover_text("Repeat this track");
                }
                let name = egui::Label::new(RichText::new(&title).strong()).truncate().sense(egui::Sense::click());
                if ui.add_sized(vec2(190.0, 26.0), name).on_hover_text("Show in the list").clicked() {
                    self.go(page, Some(id));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("✖").on_hover_text("Stop").clicked() {
                        self.player.stop();
                        self.now = None;
                        self.loading = None;
                    }
                    ui.spacing_mut().slider_width = 80.0;
                    if ui.add(egui::Slider::new(&mut self.settings.volume, 0.0..=1.0).show_value(false).trailing_fill(true)).on_hover_text("Volume").changed() {
                        self.player.set_volume(self.settings.volume);
                    }
                    ui.label("🔊");
                    let (len, mut pos) = if self.loading.is_some() { (0.0, 0.0) } else { (self.player.length(), self.player.position()) };
                    let t = |s: f32| format!("{}:{:02}", s as u32 / 60, s as u32 % 60);
                    ui.label(RichText::new(format!("{} / {}", t(pos), t(len))).weak());
                    ui.spacing_mut().slider_width = (ui.available_width() - 10.0).max(40.0);
                    if ui.add_enabled(len > 0.0, egui::Slider::new(&mut pos, 0.0..=len.max(0.1)).show_value(false).trailing_fill(true)).changed() {
                        self.player.seek(pos);
                    }
                });
            });
            if self.player.playing() {
                self.ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        });
    }

    fn toast(&mut self, ctx: &egui::Context) {
        let Some((text, error, at)) = self.message.clone() else { return };
        let left = at + if error { 9.0 } else { 5.0 } - ctx.input(|i| i.time);
        if left <= 0.0 {
            self.message = None;
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
        let r = egui::Area::new(egui::Id::unique("toast")).anchor(egui::Align2::RIGHT_BOTTOM, vec2(-20.0, -70.0)).order(egui::Order::Foreground).sense(egui::Sense::click()).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).inner_margin(12.0).show(ui, |ui| {
                ui.set_max_width(440.0);
                let c = if error { ui.visuals().error_fg_color } else { ui.visuals().text_color() };
                ui.colored_label(c, text);
            });
        });
        if r.response.clicked() {
            self.message = None;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.frame(ui);
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.film_leave();
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn run(cache: Option<PathBuf>, live: bool) -> Result<()> {
    let mut s = Settings::load();
    if cache.is_some() {
        s.cache = cache;
        s.live = false;
    }
    s.live |= live;
    let icon = image::load_from_memory(include_bytes!("../../assets/icon.png"))?.to_rgba8();
    let icon = egui::IconData { width: icon.width(), height: icon.height(), rgba: icon.into_raw() };
    let view = egui::ViewportBuilder::default()
        .with_title("RuneScape Cache Studio")
        .with_app_id("runescape-cache-studio")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([860.0, 540.0])
        .with_icon(icon);
    let o = eframe::NativeOptions { viewport: view, ..Default::default() };
    eframe::run_native("runescape-cache-studio", o, Box::new(|cc| {
        let mut app = App::new(&cc.egui_ctx, s, true);
        app.card = cc.gl.as_ref().and_then(|gl| crate::gpu::Gpu::new(gl)).map(Arc::new);
        Ok(Box::new(app))
    }))
        .map_err(|e| anyhow!("the window could not be opened: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unreadable_settings_cost_only_themselves() {
        let mut s = Settings::default();
        s.favorites.toggle("items", 4151, "Abyssal whip");
        s.outfits.push(("Mine".into(), vec![1, 2]));
        s.volume = 0.25;
        let good = serde_json::to_string(&s).unwrap();
        assert!(Settings::read(good.as_bytes()) == (s.clone(), true));
        // Written by a newer version that knows more qualities.
        let quality = format!("\"quality\":{}", serde_json::to_string(&s.quality).unwrap());
        let newer = good.replace(&quality, "\"quality\":\"Ultra\"");
        assert!(newer != good && Settings::read(newer.as_bytes()) == (s.clone(), false));
        assert!(Settings::read(b"\0\0\0\0") == (Settings::default(), false));

        let dir = std::env::temp_dir().join(format!("rsct-settings-{}", crate::sys::pid()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        assert!(Settings::load_from(&file) == Settings::default() && !file.exists());
        std::fs::write(&file, &newer).unwrap();
        for _ in 0..2 {
            assert!(Settings::load_from(&file) == s);
            // The old one is kept, once.
            let all: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|f| f.unwrap().path()).collect();
            assert_eq!(all.len(), 2);
            assert!(all.iter().any(|f| std::fs::read_to_string(f).unwrap() == newer));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

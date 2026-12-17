//! egui desktop interface. Mirrors the Tk UI in `pacify/ui.py`: sidebar
//! navigation (Discover / Installed / Updates / Settings), recommended apps,
//! grouped search results with per-source selection, package detail view,
//! light/dark themes persisted to ~/.config/pacify/settings.json, and a
//! single-flight background job runner so the UI never blocks.
//!
//! Speed improvements: manager queries run fully in parallel (Python capped
//! at 4 workers), search results stream in per-manager as they finish
//! instead of waiting for the slowest source, and icons are decoded once
//! and cached as GPU textures.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{channel, Receiver, Sender};

use eframe::egui;
use egui::{Color32, RichText};

use crate::distro::{current_distribution, Distribution};
use crate::managers::{create_managers, Manager};
use crate::metadata;
use crate::model::{Package, Update};
use crate::paths;
use crate::runner::CommandError;
use crate::setup;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Discover,
    Installed,
    Updates,
    Settings,
}

impl Page {
    fn title(&self) -> &'static str {
        match self {
            Page::Discover => "Discover",
            Page::Installed => "Installed",
            Page::Updates => "Updates",
            Page::Settings => "Settings",
        }
    }
}

#[derive(Clone)]
struct Candidate {
    package: Package,
    manager_index: usize,
    installed: bool,
}

#[derive(Clone)]
struct ResultGroup {
    title: String,
    candidates: Vec<Candidate>,
    selected: usize,
}

enum DiscoverState {
    Home,
    Results(Vec<ResultGroup>),
    Message(String),
}

enum JobResult {
    SearchChunk {
        groups: Vec<ResultGroup>,
        errors: Vec<String>,
        finished_managers: usize,
        total_managers: usize,
        total_results: usize,
        /// False for raw streamed chunks; true for the final chunk after
        /// the single metadata-enrichment pass.
        enriched: bool,
    },
    Caches {
        ready: Vec<bool>,
        setup: Vec<bool>,
        available: Vec<bool>,
        updater: Vec<bool>,
    },
    IconIndex(HashMap<String, std::path::PathBuf>),
    Texture {
        url: String,
        image: Option<([usize; 2], Vec<u8>)>,
    },
    Installed {
        groups: Vec<(usize, Vec<Package>)>,
        errors: Vec<String>,
    },
    Updates {
        groups: Vec<(usize, Vec<Update>)>,
        errors: Vec<String>,
    },
    ActionDone {
        status: String,
        refresh: Page,
        warning: Option<String>,
    },
    Detail {
        package: Package,
        manager_index: usize,
    },
    Failed {
        message: String,
        output: String,
    },
}

enum Confirm {
    Remove {
        package: Package,
        manager_index: usize,
    },
    SetupThenInstall {
        package: Package,
        manager_index: usize,
    },
    Setup {
        manager_index: usize,
    },
}

struct Theme {
    background: Color32,
    surface: Color32,
    foreground: Color32,
    muted: Color32,
    accent: Color32,
    border: Color32,
    accent_text: Color32,
}

fn theme(dark: bool) -> Theme {
    if dark {
        Theme {
            background: Color32::from_rgb(0x17, 0x1b, 0x23),
            surface: Color32::from_rgb(0x22, 0x28, 0x34),
            foreground: Color32::from_rgb(0xef, 0xf2, 0xf8),
            muted: Color32::from_rgb(0xa5, 0xaf, 0xbf),
            accent: Color32::from_rgb(0x88, 0xa0, 0xff),
            border: Color32::from_rgb(0x38, 0x41, 0x52),
            accent_text: Color32::from_rgb(0x17, 0x1b, 0x23),
        }
    } else {
        Theme {
            background: Color32::from_rgb(0xf4, 0xf6, 0xf9),
            surface: Color32::from_rgb(0xff, 0xff, 0xff),
            foreground: Color32::from_rgb(0x18, 0x22, 0x30),
            muted: Color32::from_rgb(0x66, 0x70, 0x85),
            accent: Color32::from_rgb(0x45, 0x69, 0xe8),
            border: Color32::from_rgb(0xe1, 0xe6, 0xed),
            accent_text: Color32::WHITE,
        }
    }
}

pub struct PacifyApp {
    distribution: Distribution,
    managers: Vec<Manager>,
    page: Page,
    dark: bool,
    status: String,
    busy: bool,
    sender: Sender<JobResult>,
    receiver: Receiver<JobResult>,
    query: String,
    /// 0 = all available sources, otherwise index+1 into `managers`.
    source_selection: usize,
    discover: DiscoverState,
    search_errors_shown: bool,
    installed_groups: Vec<(usize, Vec<Package>)>,
    installed_shown: HashMap<usize, usize>,
    installed_loaded: bool,
    update_groups: Vec<(usize, Vec<Update>)>,
    updates_loaded: bool,
    detail: Option<(Package, usize)>,
    confirm: Option<Confirm>,
    dialog: Option<(String, String)>,
    textures: HashMap<String, Option<egui::TextureHandle>>,
    /// Cached readiness/setup checks. egui redraws constantly, and some
    /// checks run subprocesses (flatpak remote-list, python venv probe), so
    /// they must not run per frame. Refreshed on startup, on opening
    /// Settings, and after actions complete.
    /// Background-built icon index: slug -> path. icon() is a pure
    /// hashmap lookup; it must NEVER touch the filesystem (v1.1.3 froze
    /// ~1.6s after opening doing ~18 recursive icon-theme scans plus
    /// .desktop parsing per title on the UI thread).
    icon_index: HashMap<String, std::path::PathBuf>,
    icon_index_ready: bool,
    texture_pending: HashSet<String>,
    texture_queue: VecDeque<(String, u32)>,
    texture_inflight: usize,
    ready_cache: Vec<bool>,
    setup_cache: Vec<bool>,
    available_cache: Vec<bool>,
    updater_cache: Vec<bool>,
    /// True while background manager detection is running. The window is
    /// already open; search enables when detection lands.
    detecting: bool,
    first_frame_logged: bool,
    /// True when rendering in software (llvmpipe / forced): smaller
    /// window, no shadows/animations, slower repaint cadence.
    software_render: bool,
    frame_count: u64,
    last_detection: Option<std::time::Instant>,
    last_slow_frame_log: Option<std::time::Instant>,
}

/// Installed-package names per manager, cached for 60s so repeated searches
/// do not re-list every installed package (v1.0.0 did, per manager, per
/// search, before searching).
static INSTALLED_CACHE: std::sync::Mutex<
    Option<HashMap<String, (std::time::Instant, HashSet<String>)>>,
> = std::sync::Mutex::new(None);

fn installed_names(manager: &Manager) -> HashSet<String> {
    {
        let guard = INSTALLED_CACHE.lock().unwrap();
        if let Some(cache) = guard.as_ref() {
            if let Some((at, names)) = cache.get(manager.name()) {
                if at.elapsed() < std::time::Duration::from_secs(60) {
                    return names.clone();
                }
            }
        }
    }
    let names: HashSet<String> = manager
        .installed()
        .map(|packages| {
            packages
                .iter()
                .flat_map(|pkg| {
                    [
                        pkg.name.to_lowercase(),
                        manager.package_identifier(pkg).to_lowercase(),
                    ]
                })
                .collect()
        })
        .unwrap_or_default();
    let mut guard = INSTALLED_CACHE.lock().unwrap();
    guard.get_or_insert_with(HashMap::new).insert(
        manager.name().to_string(),
        (std::time::Instant::now(), names.clone()),
    );
    names
}

impl PacifyApp {
    pub fn new() -> Self {
        Self::with_software_render(software_render_env())
    }

    pub fn with_software_render(software_render: bool) -> Self {
        let distribution = current_distribution();
        let managers: Vec<Manager> = create_managers(&distribution, false)
            .into_iter()
            .filter(|manager| manager.compatible())
            .collect();
        let (sender, receiver) = channel();
        let manager_count = managers.len();
        let mut app = Self {
            distribution,
            managers,
            page: Page::Discover,
            dark: load_theme(),
            status: "Detecting package sources…".to_string(),
            busy: false,
            sender,
            receiver,
            query: String::new(),
            source_selection: 0,
            discover: DiscoverState::Home,
            search_errors_shown: false,
            installed_groups: Vec::new(),
            installed_shown: HashMap::new(),
            installed_loaded: false,
            update_groups: Vec::new(),
            updates_loaded: false,
            detail: None,
            confirm: None,
            dialog: None,
            textures: HashMap::new(),
            icon_index: HashMap::new(),
            icon_index_ready: false,
            texture_pending: HashSet::new(),
            texture_queue: VecDeque::new(),
            texture_inflight: 0,
            ready_cache: vec![false; manager_count],
            setup_cache: vec![false; manager_count],
            available_cache: vec![false; manager_count],
            updater_cache: vec![false; manager_count],
            detecting: false,
            first_frame_logged: false,
            software_render,
            frame_count: 0,
            last_detection: None,
            last_slow_frame_log: None,
        };
        // Window first (v1.1.0): NO subprocess work before the first frame.
        // v1.0.0 ran sequential manager probes here (Flatpak 30s timeout,
        // Python venv 10s, each probe twice), so one slow/hung probe meant
        // the window never appeared. Detection now runs in parallel in the
        // background and lands via JobResult::Caches.
        paths::log_startup("app created; starting background manager detection");
        app.refresh_caches_async();
        app.start_icon_index();
        app
    }

    fn start_icon_index(&mut self) {
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let index = build_icon_index();
            paths::log_startup(&format!(
                "icon index built in {}ms ({} entries)",
                started.elapsed().as_millis(),
                index.len()
            ));
            let _ = sender.send(JobResult::IconIndex(index));
        });
    }

    /// Start queued off-thread image decodes, max 2 at a time so a page
    /// full of icons cannot saturate a 2-core machine.
    fn pump_texture_queue(&mut self) {
        while self.texture_inflight < 2 {
            let Some((url, max_dim)) = self.texture_queue.pop_front() else {
                break;
            };
            self.texture_inflight += 1;
            let sender = self.sender.clone();
            std::thread::spawn(move || {
                let image = decode_image_capped(&url, max_dim);
                let _ = sender.send(JobResult::Texture { url, image });
            });
        }
    }

    fn refresh_caches_async(&mut self) {
        self.refresh_caches_async_forced(false);
    }

    fn refresh_caches_async_forced(&mut self, force: bool) {
        if self.detecting {
            return;
        }
        // Detection cache: opening Settings repeatedly must not re-probe
        // every manager (subprocesses) each time. Actions force a refresh.
        if !force {
            if let Some(at) = self.last_detection {
                if at.elapsed() < std::time::Duration::from_secs(30) {
                    return;
                }
            }
        }
        self.detecting = true;
        let managers = self.managers.clone();
        let distribution = self.distribution.clone();
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            // Probe managers once each, throttled: on a 2-core Pentium
            // spawning every probe at once starves window presentation.
            let batch = probe_batch_size();
            let mut ready: Vec<bool> = Vec::with_capacity(managers.len());
            for chunk in managers.chunks(batch) {
                let probed: Vec<bool> = std::thread::scope(|scope| {
                    let handles: Vec<_> = chunk
                        .iter()
                        .map(|manager| {
                            scope.spawn(move || {
                                let probe_started = std::time::Instant::now();
                                let ready = manager.ready();
                                paths::log_startup(&format!(
                                    "manager {} ready={} in {}ms",
                                    manager.name(),
                                    ready,
                                    probe_started.elapsed().as_millis()
                                ));
                                ready
                            })
                        })
                        .collect();
                    handles
                        .into_iter()
                        .map(|h| h.join().unwrap_or(false))
                        .collect()
                });
                ready.extend(probed);
            }
            let setup: Vec<bool> = managers
                .iter()
                .zip(&ready)
                .map(|(manager, ready)| setup::can_setup_known(manager, &distribution, *ready))
                .collect();
            // Cache these too: settings/updates pages used to call
            // available()/updater_available() (PATH/filesystem probes)
            // on every repaint.
            let available: Vec<bool> = managers.iter().map(|m| m.available()).collect();
            let updater: Vec<bool> = managers.iter().map(|m| m.updater_available()).collect();
            paths::log_startup(&format!(
                "manager detection finished in {}ms",
                started.elapsed().as_millis()
            ));
            let _ = sender.send(JobResult::Caches {
                ready,
                setup,
                available,
                updater,
            });
        });
    }

    fn ready_manager_indexes(&self) -> Vec<usize> {
        self.ready_cache
            .iter()
            .enumerate()
            .filter(|(_, ready)| **ready)
            .map(|(index, _)| index)
            .collect()
    }

    fn start_job<F>(&mut self, status: &str, work: F)
    where
        F: FnOnce(Sender<JobResult>) + Send + 'static,
    {
        if self.busy {
            return; // Single-flight, like the Python job runner.
        }
        self.busy = true;
        self.status = status.to_string();
        let sender = self.sender.clone();
        std::thread::spawn(move || work(sender));
    }

    fn fail(sender: &Sender<JobResult>, error: CommandError) {
        let _ = sender.send(JobResult::Failed {
            message: error.message.clone(),
            output: error.output.clone(),
        });
    }

    fn do_search(&mut self) {
        let query = self.query.trim().to_string();
        if query.is_empty() {
            self.status = "Enter an application name to search.".to_string();
            return;
        }
        if self.busy {
            return;
        }
        let indexes: Vec<usize> = if self.source_selection == 0 {
            self.ready_manager_indexes()
        } else {
            vec![self.source_selection - 1]
        };
        let managers: Vec<(usize, Manager)> = indexes
            .iter()
            .map(|&index| (index, self.managers[index].clone()))
            .collect();
        let platform = self.distribution.platform.clone();
        self.discover = DiscoverState::Results(Vec::new());
        self.search_errors_shown = false;
        self.detail = None;
        self.start_job(&format!("Searching for {query}…"), move |sender| {
            let total_managers = managers.len();
            // Every manager searches in parallel and streams its chunk back
            // as soon as it finishes (Python waited for all of them).
            let (chunk_sender, chunk_receiver) = channel::<(Vec<Candidate>, Option<String>)>();
            for (index, manager) in &managers {
                let chunk_sender = chunk_sender.clone();
                let manager = manager.clone();
                let index = *index;
                let query = query.clone();
                std::thread::spawn(move || {
                    // installed() and search() concurrently (v1.0.0 ran
                    // installed first, sequentially, then searched).
                    let (installed_names, search_result) = std::thread::scope(|scope| {
                        let installed_handle = scope.spawn(|| installed_names(&manager));
                        let search_result = manager.search(&query);
                        (installed_handle.join().unwrap_or_default(), search_result)
                    });
                    match search_result {
                        Ok(packages) => {
                            let candidates = packages
                                .into_iter()
                                .map(|package| {
                                    let installed = installed_names
                                        .contains(&package.name.to_lowercase())
                                        || installed_names.contains(
                                            &manager.package_identifier(&package).to_lowercase(),
                                        );
                                    Candidate {
                                        package,
                                        manager_index: index,
                                        installed,
                                    }
                                })
                                .collect();
                            let _ = chunk_sender.send((candidates, None));
                        }
                        Err(error) => {
                            let _ = chunk_sender.send((
                                Vec::new(),
                                Some(format!("{}: {}", manager.name(), error.message)),
                            ));
                        }
                    }
                });
            }
            drop(chunk_sender);

            let mut all_candidates: Vec<Candidate> = Vec::new();
            let mut errors: Vec<String> = Vec::new();
            let mut finished = 0usize;
            for (candidates, error) in chunk_receiver {
                finished += 1;
                if let Some(error) = error {
                    errors.push(error);
                }
                all_candidates.extend(candidates);
                // Stream raw results immediately. v1.0.0 ran metadata
                // enrichment (3s network budget) after EVERY chunk before
                // showing anything, so first results were slower than the
                // Python version, which enriched once at the end.
                let total_results = all_candidates.len();
                let _ = sender.send(JobResult::SearchChunk {
                    groups: group_candidates(all_candidates.clone()),
                    errors: errors.clone(),
                    finished_managers: finished,
                    total_managers,
                    total_results,
                    enriched: false,
                });
            }
            if total_managers == 0 {
                let _ = sender.send(JobResult::SearchChunk {
                    groups: Vec::new(),
                    errors,
                    finished_managers: 0,
                    total_managers: 0,
                    total_results: 0,
                    enriched: true,
                });
                return;
            }
            // Single enrichment pass over the first 40 results, like Python.
            let first: Vec<Package> = all_candidates
                .iter()
                .take(40)
                .map(|c| c.package.clone())
                .collect();
            let metadata = metadata::lookup_many(&first, &platform);
            for (index, data) in metadata {
                if let Some(candidate) = all_candidates.get_mut(index) {
                    data.apply_to(&mut candidate.package);
                }
            }
            let total_results = all_candidates.len();
            let _ = sender.send(JobResult::SearchChunk {
                groups: group_candidates(all_candidates),
                errors,
                finished_managers: total_managers,
                total_managers,
                total_results,
                enriched: true,
            });
        });
    }

    fn load_installed(&mut self) {
        let managers: Vec<(usize, Manager)> = self
            .ready_manager_indexes()
            .into_iter()
            .map(|index| (index, self.managers[index].clone()))
            .collect();
        let platform = self.distribution.platform.clone();
        self.start_job("Loading installed applications…", move |sender| {
            let results: Vec<(usize, Result<Vec<Package>, CommandError>)> =
                parallel_map(&managers, |manager| manager.installed());
            let mut groups: Vec<(usize, Vec<Package>)> = Vec::new();
            let mut errors = Vec::new();
            let mut flat: Vec<Package> = Vec::new();
            for (index, result) in &results {
                match result {
                    Ok(packages) => {
                        flat.extend(packages.iter().cloned());
                        groups.push((*index, packages.clone()));
                    }
                    Err(error) => {
                        errors.push(format!(
                            "{}: {}",
                            managers
                                .iter()
                                .find(|(i, _)| i == index)
                                .map(|(_, m)| m.name().to_string())
                                .unwrap_or_default(),
                            error.message
                        ));
                    }
                }
            }
            // Enrich the first 50 across all managers, keyed back by
            // (manager, name) like the Python version.
            let first: Vec<Package> = flat.into_iter().take(50).collect();
            let metadata = metadata::lookup_many(&first, &platform);
            let mut by_key: HashMap<(String, String), metadata::Metadata> = HashMap::new();
            for (index, data) in metadata {
                if let Some(package) = first.get(index) {
                    by_key.insert((package.manager.clone(), package.name.clone()), data);
                }
            }
            for (_, packages) in groups.iter_mut() {
                for package in packages.iter_mut() {
                    if let Some(data) = by_key.get(&(package.manager.clone(), package.name.clone()))
                    {
                        data.apply_to(package);
                    }
                }
            }
            let _ = sender.send(JobResult::Installed { groups, errors });
        });
    }

    fn load_updates(&mut self) {
        let managers: Vec<(usize, Manager)> = self
            .ready_manager_indexes()
            .into_iter()
            .map(|index| (index, self.managers[index].clone()))
            .collect();
        self.start_job("Checking for updates…", move |sender| {
            let results = parallel_map(&managers, |manager| manager.updates());
            let mut groups = Vec::new();
            let mut errors = Vec::new();
            for (index, result) in results {
                match result {
                    Ok(updates) => groups.push((index, updates)),
                    Err(error) => errors.push(format!(
                        "{}: {}",
                        managers
                            .iter()
                            .find(|(i, _)| *i == index)
                            .map(|(_, m)| m.name().to_string())
                            .unwrap_or_default(),
                        error.message
                    )),
                }
            }
            let _ = sender.send(JobResult::Updates { groups, errors });
        });
    }

    fn run_action<F>(&mut self, status: String, done_status: String, refresh: Page, work: F)
    where
        F: FnOnce() -> Result<Option<String>, CommandError> + Send + 'static,
    {
        self.start_job(&status, move |sender| match work() {
            Ok(warning) => {
                let _ = sender.send(JobResult::ActionDone {
                    status: done_status,
                    refresh,
                    warning,
                });
            }
            Err(error) => Self::fail(&sender, error),
        });
    }

    fn install_candidate(&mut self, candidate: Candidate) {
        let manager = self.managers[candidate.manager_index].clone();
        let package = candidate.package.clone();
        if self
            .ready_cache
            .get(candidate.manager_index)
            .copied()
            .unwrap_or(false)
        {
            let refresh = self.page;
            self.run_action(
                format!("Installing {}…", package.name),
                format!("Installed {}.", package.name),
                refresh,
                move || {
                    if manager.name() == "AppImage" {
                        manager.install_catalog_item(&package)?;
                    } else {
                        manager.install_search_result(&package)?;
                    }
                    Ok(None)
                },
            );
        } else if self
            .setup_cache
            .get(candidate.manager_index)
            .copied()
            .unwrap_or(false)
        {
            self.confirm = Some(Confirm::SetupThenInstall {
                package,
                manager_index: candidate.manager_index,
            });
        } else {
            self.dialog = Some((
                "Package manager not set up".to_string(),
                format!(
                    "{} is not set up, and Pacify cannot safely set it up \
                     automatically on {}.",
                    manager.name(),
                    self.distribution.name
                ),
            ));
        }
    }

    fn open_detail(&mut self, package: Package, manager_index: usize) {
        let manager = self.managers[manager_index].clone();
        let platform = self.distribution.platform.clone();
        self.start_job(
            &format!("Loading details for {}…", package.name),
            move |sender| {
                let mut package = package;
                let data = metadata::lookup_metadata(&package, &platform);
                data.apply_to(&mut package);
                let _ = manager; // manager kept for parity with Python lookup
                let _ = sender.send(JobResult::Detail {
                    package,
                    manager_index,
                });
            },
        );
    }

    fn poll_results(&mut self, ctx: &egui::Context) {
        while let Ok(result) = self.receiver.try_recv() {
            match result {
                JobResult::Caches {
                    ready,
                    setup,
                    available,
                    updater,
                } => {
                    self.ready_cache = ready;
                    self.setup_cache = setup;
                    self.available_cache = available;
                    self.updater_cache = updater;
                    self.detecting = false;
                    self.last_detection = Some(std::time::Instant::now());
                    if !self.busy {
                        self.status = "Ready".to_string();
                    }
                }
                JobResult::IconIndex(index) => {
                    self.icon_index = index;
                    self.icon_index_ready = true;
                }
                JobResult::Texture { url, image } => {
                    self.texture_pending.remove(&url);
                    self.texture_inflight = self.texture_inflight.saturating_sub(1);
                    let handle = image.map(|(size, pixels)| {
                        let color = egui::ColorImage::from_rgba_unmultiplied(size, &pixels);
                        ctx.load_texture(url.clone(), color, egui::TextureOptions::LINEAR)
                    });
                    self.textures.insert(url, handle);
                    self.pump_texture_queue();
                }
                JobResult::SearchChunk {
                    groups,
                    errors,
                    finished_managers,
                    total_managers,
                    total_results,
                    enriched,
                } => {
                    if finished_managers >= total_managers && enriched {
                        self.busy = false;
                        if total_results == 0 {
                            self.discover = DiscoverState::Message(
                                "No matching applications were found.".to_string(),
                            );
                        } else {
                            self.discover = DiscoverState::Results(groups);
                        }
                        self.status = format!("Found {total_results} package result(s).");
                        if !errors.is_empty() && !self.search_errors_shown {
                            self.search_errors_shown = true;
                            self.dialog = Some((
                                "Pacify".to_string(),
                                format!(
                                    "Some sources could not be searched:\n{}",
                                    errors.join("\n")
                                ),
                            ));
                        }
                    } else {
                        self.discover = DiscoverState::Results(groups);
                        self.status = if finished_managers >= total_managers {
                            format!("Found {total_results} result(s); loading details…")
                        } else {
                            format!(
                                "Searching… {finished_managers}/{total_managers} sources done, \
                                 {total_results} result(s) so far"
                            )
                        };
                    }
                }
                JobResult::Installed { groups, errors } => {
                    self.busy = false;
                    self.installed_groups = groups;
                    self.installed_loaded = true;
                    self.status = "Ready".to_string();
                    if !errors.is_empty() {
                        self.dialog = Some((
                            "Pacify".to_string(),
                            format!(
                                "Some installed-package lists failed:\n{}",
                                errors.join("\n")
                            ),
                        ));
                    }
                }
                JobResult::Updates { groups, errors } => {
                    self.busy = false;
                    self.update_groups = groups;
                    self.updates_loaded = true;
                    self.status = "Ready".to_string();
                    if !errors.is_empty() {
                        self.dialog = Some((
                            "Pacify".to_string(),
                            format!("Some update checks failed:\n{}", errors.join("\n")),
                        ));
                    }
                }
                JobResult::ActionDone {
                    status,
                    refresh,
                    warning,
                } => {
                    self.busy = false;
                    self.status = status;
                    self.detail = None;
                    self.refresh_caches_async_forced(true);
                    match refresh {
                        Page::Installed => {
                            self.installed_loaded = false;
                            self.load_installed();
                        }
                        Page::Updates => {
                            self.updates_loaded = false;
                            self.load_updates();
                        }
                        Page::Discover => {
                            self.discover = DiscoverState::Home;
                        }
                        Page::Settings => {}
                    }
                    if let Some(warning) = warning {
                        self.dialog = Some(("Pacify".to_string(), warning));
                    }
                }
                JobResult::Detail {
                    package,
                    manager_index,
                } => {
                    self.busy = false;
                    self.status = "Ready".to_string();
                    self.detail = Some((package, manager_index));
                }
                JobResult::Failed { message, output } => {
                    self.busy = false;
                    self.status = "The operation failed.".to_string();
                    let mut text = message.clone();
                    if !output.is_empty() && !text.contains(&output) {
                        text = format!("{text}\n\n{output}");
                    }
                    if text.chars().count() > 5000 {
                        let tail: String = text.chars().skip(text.chars().count() - 4999).collect();
                        text = format!("…{tail}");
                    }
                    self.dialog = Some(("Pacify operation failed".to_string(), text));
                }
            }
        }
        if self.busy || self.detecting || !self.icon_index_ready || !self.texture_pending.is_empty()
        {
            // Throttled: unconditional request_repaint() pinned both
            // cores under llvmpipe software rendering (v1.1.1 chug).
            // 150ms still animates the spinner/status; idle = no repaint.
            let delay = if self.software_render { 250 } else { 150 };
            ctx.request_repaint_after(std::time::Duration::from_millis(delay));
        }
    }
}

fn parallel_map<T, F>(
    managers: &[(usize, Manager)],
    work: F,
) -> Vec<(usize, Result<T, CommandError>)>
where
    T: Send,
    F: Fn(&Manager) -> Result<T, CommandError> + Sync,
{
    // Throttled batches (2-3 at a time on low-core machines) so manager
    // subprocesses cannot starve window presentation / saturate the CPU.
    let mut out = Vec::with_capacity(managers.len());
    for chunk in managers.chunks(probe_batch_size()) {
        let batch: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|(index, manager)| {
                    let work = &work;
                    scope.spawn(move || (*index, work(manager)))
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().expect("manager worker panicked"))
                .collect()
        });
        out.extend(batch);
    }
    out
}

fn group_candidates(candidates: Vec<Candidate>) -> Vec<ResultGroup> {
    // O(n) via a name -> group index map (v1.0.0 rescanned all groups and
    // re-lowercased every title for each candidate: O(n^2)).
    let mut groups: Vec<ResultGroup> = Vec::new();
    let mut index_by_key: HashMap<String, usize> = HashMap::new();
    for candidate in candidates {
        let key = candidate.package.name.to_lowercase();
        match index_by_key.get(&key) {
            Some(&index) => groups[index].candidates.push(candidate),
            None => {
                index_by_key.insert(key, groups.len());
                groups.push(ResultGroup {
                    title: candidate.package.name.clone(),
                    candidates: vec![candidate],
                    selected: 0,
                });
            }
        }
    }
    groups
}

/// Concurrent manager probes: 1 on <=2-core machines (probes must never
/// starve window presentation on a 2-core Pentium), else 3.
fn probe_batch_size() -> usize {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2);
    if cores <= 2 {
        1
    } else {
        3
    }
}

fn software_render_env() -> bool {
    std::env::var("PACIFY_SOFTWARE_RENDER")
        .map(|v| v == "1")
        .unwrap_or(false)
        || std::env::var("LIBGL_ALWAYS_SOFTWARE")
            .map(|v| v == "1")
            .unwrap_or(false)
}

/// Per-launch alive marker for the launcher watchdog: proves THIS launch
/// reached GL/first frame, without racing the shared startup log.
fn write_launch_marker(stage: &str) {
    if let Ok(path) = std::env::var("PACIFY_LAUNCH_MARKER") {
        if !path.is_empty() {
            use std::io::Write;
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                let _ = writeln!(file, "{stage}");
            }
        }
    }
}

fn load_theme() -> bool {
    let path = paths::config_dir().join("settings.json");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| {
            value
                .get("theme")
                .and_then(|theme| theme.as_str())
                .map(|theme| theme == "dark")
        })
        .unwrap_or(false)
}

fn save_theme(dark: bool) -> Result<(), String> {
    let dir = paths::config_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let value = serde_json::json!({"theme": if dark { "dark" } else { "light" }});
    std::fs::write(
        dir.join("settings.json"),
        serde_json::to_string(&value).unwrap_or_default(),
    )
    .map_err(|e| e.to_string())
}

impl eframe::App for PacifyApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // Fully opaque: eframe's default clear alpha (180/255) must never
        // make the window look transparent/invisible on old compositors.
        let bg = theme(self.dark).background;
        [
            bg.r() as f32 / 255.0,
            bg.g() as f32 / 255.0,
            bg.b() as f32 / 255.0,
            1.0,
        ]
    }

    fn ui(&mut self, root_ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let frame_started = std::time::Instant::now();
        self.frame_count += 1;
        if !self.first_frame_logged {
            self.first_frame_logged = true;
            paths::log_startup("first frame rendered (window open)");
            write_launch_marker("first-frame");
        }
        if self.frame_count <= 3 {
            // Explicitly ask the WM to map/focus us on the first frames.
            let ctx = root_ui.ctx();
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            if self.frame_count == 3 {
                let rect = ctx.input(|i| i.viewport().outer_rect);
                paths::log_startup(&format!(
                    "viewport outer_rect={rect:?} software_render={}",
                    self.software_render
                ));
            }
        }
        let ctx = root_ui.ctx().clone();
        self.poll_results(&ctx);
        let theme = theme(self.dark);
        let mut visuals = if self.dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        visuals.panel_fill = theme.background;
        visuals.window_fill = theme.surface;
        visuals.override_text_color = Some(theme.foreground);
        visuals.hyperlink_color = theme.accent;
        if self.software_render {
            // llvmpipe on a Pentium: shadows are pure CPU cost.
            visuals.window_shadow = egui::epaint::Shadow::NONE;
            visuals.popup_shadow = egui::epaint::Shadow::NONE;
        }
        ctx.set_visuals(visuals);
        if self.software_render {
            ctx.style_mut_of(ctx.theme(), |style| style.animation_time = 0.0);
        }

        egui::Panel::left("sidebar")
            .exact_size(205.0)
            .frame(
                egui::Frame::new()
                    .fill(theme.surface)
                    .stroke(egui::Stroke::new(1.0, theme.border))
                    .inner_margin(egui::Margin::same(16)),
            )
            .show(root_ui, |ui| {
                ui.label(
                    RichText::new("Pacify")
                        .size(22.0)
                        .strong()
                        .color(theme.accent),
                );
                ui.label(
                    RichText::new("Software, all in one place")
                        .size(9.0)
                        .color(theme.muted),
                );
                ui.add_space(18.0);
                for page in [
                    Page::Discover,
                    Page::Installed,
                    Page::Updates,
                    Page::Settings,
                ] {
                    let active = self.page == page && self.detail.is_none();
                    let button = egui::Button::new(RichText::new(page.title()).color(if active {
                        Color32::WHITE
                    } else {
                        theme.foreground
                    }))
                    .fill(if active { theme.accent } else { theme.surface })
                    .stroke(egui::Stroke::new(1.0, theme.border))
                    .min_size(egui::vec2(ui.available_width(), 36.0));
                    if ui.add_enabled(!self.busy, button).clicked() {
                        self.page = page;
                        self.detail = None;
                        match page {
                            Page::Installed if !self.installed_loaded => self.load_installed(),
                            Page::Updates if !self.updates_loaded => self.load_updates(),
                            Page::Settings => self.refresh_caches_async(),
                            _ => {}
                        }
                    }
                    ui.add_space(6.0);
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.label(
                        RichText::new(format!("Version {VERSION}"))
                            .size(9.0)
                            .color(theme.muted),
                    );
                });
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme.background)
                    .inner_margin(egui::Margin::symmetric(30, 20)),
            )
            .show(root_ui, |ui| {
                ui.horizontal(|ui| {
                    let title = match &self.detail {
                        Some((package, _)) => package.name.clone(),
                        None => self.page.title().to_string(),
                    };
                    ui.label(RichText::new(title).size(22.0).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.busy {
                            ui.spinner();
                        }
                        if self.detail.is_none() && self.page == Page::Updates {
                            if accent_button(ui, &theme, "Update all").clicked() {
                                self.update_all();
                            }
                        }
                    });
                });
                ui.add_space(10.0);
                let available = ui.available_height() - 24.0;
                egui::ScrollArea::vertical()
                    .max_height(available)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.detail.is_some() {
                            self.detail_page(ui, &theme);
                        } else {
                            match self.page {
                                Page::Discover => self.discover_page(ui, &theme),
                                Page::Installed => self.installed_page(ui, &theme),
                                Page::Updates => self.updates_page(ui, &theme),
                                Page::Settings => self.settings_page(ui, &theme),
                            }
                        }
                    });
                ui.label(RichText::new(&self.status).size(10.0).color(theme.muted));
            });

        self.confirm_dialog(&ctx, &theme);
        self.message_dialog(&ctx);
        // Frame watchdog: a freeze report should name the stage. Any
        // frame over 250ms is logged (throttled to once per 5s).
        let frame_ms = frame_started.elapsed().as_millis();
        if frame_ms > 250
            && self
                .last_slow_frame_log
                .map(|at| at.elapsed() >= std::time::Duration::from_secs(5))
                .unwrap_or(true)
        {
            self.last_slow_frame_log = Some(std::time::Instant::now());
            paths::log_startup(&format!(
                "slow frame: {}ms page={} frame={} busy={} detecting={} icon_index_ready={}",
                frame_ms,
                self.page.title(),
                self.frame_count,
                self.busy,
                self.detecting,
                self.icon_index_ready
            ));
        }
    }
}

impl PacifyApp {
    fn update_all(&mut self) {
        let managers: Vec<Manager> = self
            .ready_manager_indexes()
            .into_iter()
            .map(|index| self.managers[index].clone())
            .filter(|manager| manager.name() != "AppImage")
            .collect();
        self.start_job("Updating everything…", move |sender| {
            let mut updated = Vec::new();
            let mut errors = Vec::new();
            for manager in &managers {
                match manager.update_all() {
                    Ok(_) => updated.push(manager.name().to_string()),
                    Err(error) => errors.push(format!("{}: {}", manager.name(), error.message)),
                }
            }
            let mut status = format!(
                "Updated: {}.",
                if updated.is_empty() {
                    "none".to_string()
                } else {
                    updated.join(", ")
                }
            );
            let warning = if errors.is_empty() {
                None
            } else {
                status.push_str(&format!(" Errors: {}", errors.join("; ")));
                Some(status.clone())
            };
            let _ = sender.send(JobResult::ActionDone {
                status,
                refresh: Page::Updates,
                warning,
            });
        });
    }

    fn discover_page(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        let mut search_clicked = false;
        ui.horizontal(|ui| {
            let entry = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("Search applications")
                    .desired_width(ui.available_width() - 430.0),
            );
            if entry.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                search_clicked = true;
            }
            let ready = self.ready_manager_indexes();
            let selected_text = if self.source_selection == 0 {
                "All available sources".to_string()
            } else {
                self.managers[self.source_selection - 1].name().to_string()
            };
            egui::ComboBox::from_id_salt("source")
                .selected_text(selected_text)
                .width(180.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.source_selection, 0, "All available sources");
                    for index in ready {
                        ui.selectable_value(
                            &mut self.source_selection,
                            index + 1,
                            self.managers[index].name(),
                        );
                    }
                });
            if accent_button(ui, theme, "Search").clicked() {
                search_clicked = true;
            }
            let has_appimage = self.managers.iter().any(|m| m.name() == "AppImage");
            if has_appimage && ui.button("Add local AppImage…").clicked() {
                self.add_local_appimage();
            }
        });
        ui.label(
            RichText::new("Search package names and descriptions in the enabled sources.")
                .size(10.0)
                .color(theme.muted),
        );
        ui.add_space(12.0);
        if search_clicked {
            self.do_search();
        }

        // Take the state out so rendering can borrow self for icons
        // without cloning every group each frame.
        let mut discover = std::mem::replace(&mut self.discover, DiscoverState::Home);
        let mut find_app: Option<String> = None;
        match &mut discover {
            DiscoverState::Home => {
                section_heading(ui, theme, "Recommended apps", 0);
                let categories: &[(&str, &[&str])] = &[
                    (
                        "Popular",
                        &["Firefox", "Spotify", "VLC", "Discord", "Visual Studio Code"],
                    ),
                    (
                        "Productivity",
                        &["LibreOffice", "Obsidian", "Thunderbird", "GIMP"],
                    ),
                    (
                        "Development",
                        &["Visual Studio Code", "Git", "Docker", "Node.js"],
                    ),
                    ("Media", &["VLC", "Spotify", "Audacity", "OBS Studio"]),
                    (
                        "Utilities",
                        &["7-Zip", "KeePassXC", "LocalSend", "qBittorrent"],
                    ),
                ];
                let mut find: Option<String> = None;
                for (category, apps) in categories {
                    section_heading(ui, theme, category, 0);
                    for app in *apps {
                        card(ui, theme, |ui| {
                            self.icon(ui, theme, app, None);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(*app).strong());
                                ui.label(
                                    RichText::new("Recommended").size(9.0).color(theme.accent),
                                );
                                ui.label(
                                    RichText::new(
                                        "Search enabled package sources for this application.",
                                    )
                                    .size(9.0)
                                    .color(theme.muted),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("Find").clicked() {
                                        find = Some(app.to_string());
                                    }
                                },
                            );
                        });
                    }
                }
                ui.label(
                    RichText::new(
                        "Recommendations are shortcuts to live search results, \
                         not availability claims.",
                    )
                    .size(9.0)
                    .color(theme.muted),
                );
                find_app = find;
            }
            DiscoverState::Message(message) => {
                ui.label(RichText::new(message.clone()).size(10.0).color(theme.muted));
            }
            DiscoverState::Results(groups) => {
                let mut action: Option<Candidate> = None;
                let mut detail: Option<(Package, usize)> = None;
                let mut select: Option<(usize, usize)> = None;
                // Render from the taken groups (no per-frame clone of every
                // candidate); selection changes write back into `groups`.
                let mut groups_taken = std::mem::take(groups);
                for (group_index, group) in groups_taken.iter().enumerate() {
                    let first = &group.candidates[0];
                    let selected = &group.candidates[group.selected];
                    card(ui, theme, |ui| {
                        self.icon(ui, theme, &group.title, first.package.icon_url.as_deref());
                        ui.vertical(|ui| {
                            if ui
                                .link(RichText::new(&group.title).strong().color(theme.accent))
                                .clicked()
                            {
                                let mut package = selected.package.clone();
                                package.installed = selected.installed;
                                detail = Some((package, selected.manager_index));
                            }
                            let subtitle = if selected.package.version.is_empty() {
                                selected.package.manager.clone()
                            } else {
                                format!(
                                    "{} · {}",
                                    selected.package.manager, selected.package.version
                                )
                            };
                            ui.label(RichText::new(subtitle).size(9.0).color(theme.accent));
                            ui.label(
                                RichText::new(if selected.package.description.is_empty() {
                                    "No description provided by this source."
                                } else {
                                    &selected.package.description
                                })
                                .size(9.0)
                                .color(theme.muted),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let label = if selected.installed {
                                "Remove"
                            } else {
                                "Install"
                            };
                            if accent_button(ui, theme, label).clicked() {
                                action = Some(selected.clone());
                            }
                            // Source picker, deduplicated by label.
                            let mut labels: Vec<(usize, String)> = Vec::new();
                            for (candidate_index, candidate) in group.candidates.iter().enumerate()
                            {
                                let label = source_label(candidate);
                                if !labels.iter().any(|(_, l)| *l == label) {
                                    labels.push((candidate_index, label));
                                }
                            }
                            if labels.len() > 1 {
                                let current = source_label(selected);
                                egui::ComboBox::from_id_salt(format!("source-{group_index}"))
                                    .selected_text(current)
                                    .width(150.0)
                                    .show_ui(ui, |ui| {
                                        for (candidate_index, label) in labels {
                                            if ui
                                                .selectable_label(
                                                    candidate_index == group.selected,
                                                    label,
                                                )
                                                .clicked()
                                            {
                                                // Selection is applied after the
                                                // render loop via `select`.
                                                select = Some((group_index, candidate_index));
                                            }
                                        }
                                    });
                            }
                        });
                    });
                }
                if let Some((group_index, candidate_index)) = select {
                    if let Some(group) = groups_taken.get_mut(group_index) {
                        group.selected = candidate_index;
                    }
                }
                *groups = groups_taken;
                if let Some((package, manager_index)) = detail {
                    self.open_detail(package, manager_index);
                }
                if let Some(candidate) = action {
                    if candidate.installed {
                        self.confirm = Some(Confirm::Remove {
                            package: candidate.package.clone(),
                            manager_index: candidate.manager_index,
                        });
                    } else {
                        self.install_candidate(candidate);
                    }
                }
            }
        }
        self.discover = discover;
        if let Some(app) = find_app {
            self.query = app;
            self.do_search();
        }
    }

    fn add_local_appimage(&mut self) {
        let Some(index) = self.managers.iter().position(|m| m.name() == "AppImage") else {
            return;
        };
        let manager = self.managers[index].clone();
        let refresh = self.page;
        self.start_job("Installing local AppImage…", move |sender| {
            let picked = rfd::FileDialog::new()
                .set_title("Choose an AppImage")
                .add_filter("AppImage", &["AppImage", "appimage"])
                .add_filter("All files", &["*"])
                .pick_file();
            match picked {
                None => {
                    let _ = sender.send(JobResult::ActionDone {
                        status: "Ready".to_string(),
                        refresh,
                        warning: None,
                    });
                }
                Some(path) => match manager.install(&path.to_string_lossy()) {
                    Ok(_) => {
                        let _ = sender.send(JobResult::ActionDone {
                            status: "AppImage installed and added to your app menu.".to_string(),
                            refresh,
                            warning: None,
                        });
                    }
                    Err(error) => Self::fail(&sender, error),
                },
            }
        });
    }

    fn installed_page(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        if !self.installed_loaded && !self.busy {
            self.load_installed();
        }
        let groups = std::mem::take(&mut self.installed_groups);
        if groups.iter().all(|(_, packages)| packages.is_empty()) && self.installed_loaded {
            ui.label(
                RichText::new("No installed applications were reported by the available sources.")
                    .size(10.0)
                    .color(theme.muted),
            );
            self.installed_groups = groups;
            return;
        }
        let mut remove: Option<(Package, usize)> = None;
        let mut update: Option<(Package, usize)> = None;
        let mut detail: Option<(Package, usize)> = None;
        for (manager_index, packages) in &groups {
            if packages.is_empty() {
                continue;
            }
            let manager = self.managers[*manager_index].clone();
            section_heading(ui, theme, manager.name(), packages.len());
            let shown = *self.installed_shown.get(manager_index).unwrap_or(&100);
            for package in packages.iter().take(shown) {
                card(ui, theme, |ui| {
                    self.icon(ui, theme, &package.name, package.icon_url.as_deref());
                    ui.vertical(|ui| {
                        if ui
                            .link(RichText::new(&package.name).strong().color(theme.accent))
                            .clicked()
                        {
                            detail = Some((package.clone(), *manager_index));
                        }
                        ui.label(
                            RichText::new(if package.version.is_empty() {
                                manager.name().to_string()
                            } else {
                                package.version.clone()
                            })
                            .size(9.0)
                            .color(theme.accent),
                        );
                        ui.label(
                            RichText::new(if package.description.is_empty() {
                                "Installed application"
                            } else {
                                &package.description
                            })
                            .size(9.0)
                            .color(theme.muted),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Remove").clicked() {
                            remove = Some((package.clone(), *manager_index));
                        }
                        if manager.name() == "AppImage"
                            && accent_button(ui, theme, "Update").clicked()
                        {
                            update = Some((package.clone(), *manager_index));
                        }
                    });
                });
            }
            if packages.len() > shown {
                card(ui, theme, |ui| {
                    ui.label(format!("Showing {shown} of {}", packages.len()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Show more").clicked() {
                            self.installed_shown.insert(*manager_index, shown + 100);
                        }
                    });
                });
            }
        }
        self.installed_groups = groups;
        if let Some((package, manager_index)) = detail {
            self.open_detail(package, manager_index);
        }
        if let Some((package, manager_index)) = remove {
            self.confirm = Some(Confirm::Remove {
                package,
                manager_index,
            });
        }
        if let Some((package, manager_index)) = update {
            let manager = self.managers[manager_index].clone();
            let name = package.name.clone();
            self.run_action(
                format!("Updating {name}…"),
                format!("Updated {name}."),
                Page::Installed,
                move || manager.update_package(&name).map(|_| None),
            );
        }
    }

    fn updates_page(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        if !self.updates_loaded && !self.busy {
            self.load_updates();
        }
        let groups = std::mem::take(&mut self.update_groups);
        let total: usize = groups.iter().map(|(_, updates)| updates.len()).sum();
        if total == 0 && self.updates_loaded {
            ui.label(
                RichText::new("Your installed packages are up to date.")
                    .size(10.0)
                    .color(theme.muted),
            );
        }
        let mut update: Option<(String, usize)> = None;
        let mut detail: Option<(Package, usize)> = None;
        for (manager_index, updates) in &groups {
            if updates.is_empty() {
                continue;
            }
            let manager = self.managers[*manager_index].clone();
            section_heading(ui, theme, manager.name(), updates.len());
            for item in updates {
                card(ui, theme, |ui| {
                    self.icon(ui, theme, &item.name, None);
                    ui.vertical(|ui| {
                        if ui
                            .link(RichText::new(&item.name).strong().color(theme.accent))
                            .clicked()
                        {
                            let mut package = Package::new(manager.name(), item.name.clone())
                                .with_version(item.current_version.clone())
                                .installed(true);
                            package.description = "Update available".to_string();
                            detail = Some((package, *manager_index));
                        }
                        let subtitle =
                            if item.current_version.is_empty() && item.new_version.is_empty() {
                                manager.name().to_string()
                            } else {
                                format!("{} → {}", item.current_version, item.new_version)
                            };
                        ui.label(RichText::new(subtitle).size(9.0).color(theme.accent));
                        ui.label(
                            RichText::new("Update available")
                                .size(9.0)
                                .color(theme.muted),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if accent_button(ui, theme, "Update").clicked() {
                            update = Some((item.name.clone(), *manager_index));
                        }
                    });
                });
            }
        }
        if self.managers.iter().enumerate().any(|(index, m)| {
            m.name() == "AppImage" && self.available_cache.get(index).copied().unwrap_or(false)
        }) {
            ui.add_space(8.0);
            ui.label(
                RichText::new(
                    "AppImage updates require update information inside the image \
                     and an installed AppImageUpdate. Use Update beside an \
                     installed image on the Installed page.",
                )
                .size(9.0)
                .color(theme.muted),
            );
        }
        self.update_groups = groups;
        if let Some((package, manager_index)) = detail {
            self.open_detail(package, manager_index);
        }
        if let Some((name, manager_index)) = update {
            let manager = self.managers[manager_index].clone();
            self.run_action(
                format!("Updating {name}…"),
                format!("Updated {name}."),
                Page::Updates,
                move || manager.update_package(&name).map(|_| None),
            );
        }
    }

    fn settings_page(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        section_heading(ui, theme, "System", 0);
        card(ui, theme, |ui| {
            self.icon(ui, theme, "Distribution", None);
            ui.vertical(|ui| {
                ui.label(RichText::new("Distribution").strong());
                ui.label(
                    RichText::new(&self.distribution.name)
                        .size(9.0)
                        .color(theme.accent),
                );
                ui.label(
                    RichText::new(format!(
                        "Detected from /etc/os-release · ID: {}",
                        if self.distribution.identifier.is_empty() {
                            "unknown"
                        } else {
                            &self.distribution.identifier
                        }
                    ))
                    .size(9.0)
                    .color(theme.muted),
                );
            });
        });

        section_heading(ui, theme, "Package managers", 0);
        let mut setup_index: Option<usize> = None;
        let managers = self.managers.clone();
        for (index, manager) in managers.iter().enumerate() {
            let (status, detail) = if manager.name() == "AppImage" {
                (
                    "Available",
                    if self.updater_cache.get(index).copied().unwrap_or(false) {
                        "Built-in installer · AppImageUpdate detected"
                    } else {
                        "Built-in installer · AppImageUpdate not installed"
                    },
                )
            } else if self.ready_cache.get(index).copied().unwrap_or(false) {
                ("Available", "Ready to search and manage packages")
            } else if !manager.compatible() {
                ("Not compatible", "Not compatible with this system")
            } else {
                (
                    "Not set up",
                    "Install or configure this package manager to enable this source.",
                )
            };
            let can_setup = !self.ready_cache.get(index).copied().unwrap_or(false)
                && manager.name() != "AppImage"
                && self.setup_cache.get(index).copied().unwrap_or(false);
            card(ui, theme, |ui| {
                self.icon(ui, theme, manager.name(), None);
                ui.vertical(|ui| {
                    ui.label(RichText::new(manager.name()).strong());
                    ui.label(RichText::new(status).size(9.0).color(theme.accent));
                    ui.label(RichText::new(detail).size(9.0).color(theme.muted));
                });
                if can_setup {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Set up").clicked() {
                            setup_index = Some(index);
                        }
                    });
                }
            });
        }
        if let Some(index) = setup_index {
            self.confirm = Some(Confirm::Setup {
                manager_index: index,
            });
        }

        section_heading(ui, theme, "Appearance", 0);
        let mut toggle = false;
        card(ui, theme, |ui| {
            self.icon(ui, theme, "Theme", None);
            ui.vertical(|ui| {
                ui.label(RichText::new("Theme").strong());
                ui.label(
                    RichText::new(if self.dark { "Dark" } else { "Light" })
                        .size(9.0)
                        .color(theme.accent),
                );
                ui.label(
                    RichText::new("Change the application appearance.")
                        .size(9.0)
                        .color(theme.muted),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Toggle theme").clicked() {
                    toggle = true;
                }
            });
        });
        if toggle {
            match save_theme(!self.dark) {
                Ok(()) => self.dark = !self.dark,
                Err(error) => {
                    self.dialog = Some(("Pacify".to_string(), error));
                }
            }
        }
        ui.add_space(8.0);
        ui.label(
            RichText::new(
                "System package changes use PolicyKit authorization. \
                 Pacify itself never runs as root.",
            )
            .size(9.0)
            .color(theme.muted),
        );
    }

    fn detail_page(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        let Some((package, manager_index)) = self.detail.clone() else {
            return;
        };
        if ui.button("← Back").clicked() {
            self.detail = None;
            match self.page {
                Page::Installed => {
                    self.installed_loaded = false;
                    self.load_installed();
                }
                Page::Updates => {
                    self.updates_loaded = false;
                    self.load_updates();
                }
                _ => {}
            }
            return;
        }
        ui.add_space(8.0);
        section_heading(ui, theme, &package.name, 0);
        let mut action: Option<Candidate> = None;
        card(ui, theme, |ui| {
            self.icon(ui, theme, &package.name, None);
            ui.vertical(|ui| {
                ui.label(RichText::new(&package.name).strong());
                ui.label(
                    RichText::new(format!(
                        "{} · {}",
                        package.manager,
                        if package.version.is_empty() {
                            "Version not provided"
                        } else {
                            &package.version
                        }
                    ))
                    .size(9.0)
                    .color(theme.accent),
                );
                ui.label(
                    RichText::new(if package.description.is_empty() {
                        "No description was provided by this package source."
                    } else {
                        &package.description
                    })
                    .size(9.0)
                    .color(theme.muted),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if package.installed {
                    "Remove"
                } else {
                    "Install"
                };
                if accent_button(ui, theme, label).clicked() {
                    action = Some(Candidate {
                        package: package.clone(),
                        manager_index,
                        installed: package.installed,
                    });
                }
            });
        });
        if let Some(homepage) = &package.homepage {
            card(ui, theme, |ui| {
                self.icon(ui, theme, "Website", None);
                ui.vertical(|ui| {
                    ui.label(RichText::new("Website").strong());
                    ui.label(RichText::new(homepage).size(9.0).color(theme.accent));
                    ui.label(
                        RichText::new("Project homepage")
                            .size(9.0)
                            .color(theme.muted),
                    );
                });
            });
        }
        if let Some(license) = &package.license {
            card(ui, theme, |ui| {
                self.icon(ui, theme, "License", None);
                ui.vertical(|ui| {
                    ui.label(RichText::new("License").strong());
                    ui.label(RichText::new(license).size(9.0).color(theme.accent));
                    ui.label(
                        RichText::new("License reported by the source")
                            .size(9.0)
                            .color(theme.muted),
                    );
                });
            });
        }
        section_heading(ui, theme, "Screenshots", package.screenshots.len());
        if package.screenshots.is_empty() {
            ui.label(
                RichText::new("No screenshots are provided by this package source.")
                    .size(10.0)
                    .color(theme.muted),
            );
        }
        for screenshot in &package.screenshots {
            if let Some(texture) = self.texture(screenshot, 1024) {
                let size = texture.resolution_vec2();
                let scale = (700.0 / size.x).min(1.0);
                ui.image((texture.id(), size * scale));
                ui.add_space(6.0);
            } else {
                card(ui, theme, |ui| {
                    ui.label(RichText::new(screenshot).size(9.0).color(theme.muted));
                });
            }
        }
        section_heading(ui, theme, "Reviews", package.reviews.len());
        if package.reviews.is_empty() {
            ui.label(
                RichText::new("No review data is provided by this package source.")
                    .size(10.0)
                    .color(theme.muted),
            );
        }
        for review in &package.reviews {
            card(ui, theme, |ui| {
                ui.label(review);
            });
        }
        ui.add_space(8.0);
        ui.label(
            RichText::new(
                "Details are limited to the selected source. Pacify does not \
                 invent ratings, reviews, or screenshots.",
            )
            .size(9.0)
            .color(theme.muted),
        );
        if let Some(candidate) = action {
            if candidate.installed {
                self.confirm = Some(Confirm::Remove {
                    package: candidate.package,
                    manager_index: candidate.manager_index,
                });
            } else {
                self.install_candidate(candidate);
            }
        }
    }

    fn icon(&mut self, ui: &mut egui::Ui, theme: &Theme, title: &str, icon_url: Option<&str>) {
        let texture = icon_url.and_then(|url| self.texture(url, 96));
        if let Some(texture) = texture {
            ui.image((texture.id(), egui::vec2(48.0, 48.0)));
            return;
        }
        // Pure hashmap lookup in the background-built index. No
        // filesystem access here, ever: v1.1.3 scanned icon themes and
        // .desktop files inline per title and froze the window.
        let slug = slugify(title);
        let local = self
            .icon_index
            .get(&slug)
            .or_else(|| self.icon_index.get(&slug.replace('-', "")))
            .or_else(|| self.icon_index.get(&title.to_lowercase()))
            .cloned();
        if let Some(path) = local {
            if let Some(texture) = self.texture(&format!("file://{}", path.display()), 96) {
                ui.image((texture.id(), egui::vec2(48.0, 48.0)));
                return;
            }
        }
        let letter = title
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "◇".to_string());
        let (rect, _) = ui.allocate_exact_size(egui::vec2(48.0, 48.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 8.0, theme.accent);
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            letter,
            egui::FontId::proportional(17.0),
            theme.accent_text,
        );
    }

    fn texture(&mut self, url: &str, max_dim: u32) -> Option<egui::TextureHandle> {
        if let Some(cached) = self.textures.get(url) {
            return cached.clone();
        }
        // Decode off-thread (queued, max 2 concurrent); monogram /
        // placeholder shows until JobResult::Texture lands.
        if self.texture_pending.insert(url.to_string()) {
            self.texture_queue.push_back((url.to_string(), max_dim));
            self.pump_texture_queue();
        }
        None
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context, theme: &Theme) {
        let Some(confirm) = &self.confirm else {
            return;
        };
        let (title, body, yes_label) = match confirm {
            Confirm::Remove { package, .. } => (
                "Remove application",
                format!(
                    "Remove {} from {}?\n\nThe package manager will preserve \
                     user configuration where possible.",
                    package.name, package.manager
                ),
                "Remove",
            ),
            Confirm::SetupThenInstall {
                package,
                manager_index,
            } => (
                "Set up package manager",
                format!(
                    "{} is not set up yet. Set it up now and then install {}?",
                    self.managers[*manager_index].name(),
                    package.name
                ),
                "Set up and install",
            ),
            Confirm::Setup { manager_index } => (
                "Set up package manager",
                format!(
                    "Set up {} for this user?",
                    self.managers[*manager_index].name()
                ),
                "Set up",
            ),
        };
        let mut decision: Option<bool> = None;
        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label(body);
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if accent_button(ui, theme, yes_label).clicked() {
                        decision = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        decision = Some(false);
                    }
                });
            });
        match decision {
            Some(false) => self.confirm = None,
            Some(true) => {
                let confirm = self.confirm.take().unwrap();
                match confirm {
                    Confirm::Remove {
                        package,
                        manager_index,
                    } => {
                        let manager = self.managers[manager_index].clone();
                        let identifier = manager.package_identifier(&package);
                        let name = package.name.clone();
                        let refresh = self.page;
                        self.run_action(
                            format!("Removing {name}…"),
                            format!("Removed {name}."),
                            refresh,
                            move || manager.remove(&identifier).map(|_| None),
                        );
                    }
                    Confirm::SetupThenInstall {
                        package,
                        manager_index,
                    } => {
                        let manager = self.managers[manager_index].clone();
                        let distribution = self.distribution.clone();
                        let name = package.name.clone();
                        let refresh = self.page;
                        self.run_action(
                            format!("Setting up {}…", manager.name()),
                            format!("Installed {name}."),
                            refresh,
                            move || {
                                setup::setup_manager(&manager, &distribution)?;
                                if manager.name() == "AppImage" {
                                    manager.install_catalog_item(&package)?;
                                } else {
                                    manager.install_search_result(&package)?;
                                }
                                Ok(None)
                            },
                        );
                    }
                    Confirm::Setup { manager_index } => {
                        let manager = self.managers[manager_index].clone();
                        let distribution = self.distribution.clone();
                        let name = manager.name().to_string();
                        self.run_action(
                            format!("Setting up {name}…"),
                            format!("{name} is set up."),
                            Page::Settings,
                            move || {
                                setup::setup_manager(&manager, &distribution)?;
                                Ok(None)
                            },
                        );
                    }
                }
            }
            None => {}
        }
    }

    fn message_dialog(&mut self, ctx: &egui::Context) {
        let Some((title, body)) = self.dialog.clone() else {
            return;
        };
        let mut close = false;
        egui::Window::new(title)
            .collapsible(false)
            .resizable(true)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        ui.label(body);
                    });
                if ui.button("OK").clicked() {
                    close = true;
                }
            });
        if close {
            self.dialog = None;
        }
    }
}

fn source_label(candidate: &Candidate) -> String {
    if candidate.package.manager == "Flatpak" {
        if let Some(source) = &candidate.package.source {
            return format!("Flatpak · {source}");
        }
    }
    candidate.package.manager.clone()
}

fn section_heading(ui: &mut egui::Ui, theme: &Theme, title: &str, count: usize) {
    ui.add_space(10.0);
    let text = if count > 0 {
        format!("{title} · {count}")
    } else {
        title.to_string()
    };
    ui.label(RichText::new(text).size(10.0).strong().color(theme.muted));
    ui.add_space(4.0);
}

fn card<F>(ui: &mut egui::Ui, theme: &Theme, content: F)
where
    F: FnOnce(&mut egui::Ui),
{
    egui::Frame::new()
        .fill(theme.surface)
        .stroke(egui::Stroke::new(1.0, theme.border))
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_width(ui.available_width());
                content(ui);
            });
        });
    ui.add_space(5.0);
}

fn accent_button(ui: &mut egui::Ui, theme: &Theme, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).color(theme.accent_text))
            .fill(theme.accent)
            .stroke(egui::Stroke::new(1.0, theme.border)),
    )
}

fn slugify(value: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for c in value.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

/// Decode (and cap) an image OFF the UI thread. Returns RGBA pixels;
/// only the GPU texture upload happens on the UI thread.
fn decode_image_capped(url: &str, max_dim: u32) -> Option<([usize; 2], Vec<u8>)> {
    let path = url.strip_prefix("file://")?;
    // Refuse absurd files before decoding (icons/screenshots only).
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > 32 * 1024 * 1024 {
        return None;
    }
    let image = image::open(path).ok()?;
    let image = if image.width() > max_dim || image.height() > max_dim {
        image.thumbnail(max_dim, max_dim)
    } else {
        image
    };
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some((size, rgba.into_raw()))
}

fn icon_roots() -> Vec<std::path::PathBuf> {
    // Extra roots for tests / unusual themes (colon-separated).
    if let Ok(extra) = std::env::var("PACIFY_ICON_ROOTS") {
        if !extra.is_empty() {
            return extra.split(':').map(std::path::PathBuf::from).collect();
        }
    }
    let home = paths::home_dir();
    vec![
        home.join(".local/share/icons"),
        home.join(".local/share/pixmaps"),
        std::path::PathBuf::from("/usr/share/icons"),
        std::path::PathBuf::from("/usr/share/pixmaps"),
        std::path::PathBuf::from("/var/lib/flatpak/exports/share/icons"),
    ]
}

fn desktop_dirs() -> Vec<std::path::PathBuf> {
    if let Ok(extra) = std::env::var("PACIFY_DESKTOP_DIRS") {
        if !extra.is_empty() {
            return extra.split(':').map(std::path::PathBuf::from).collect();
        }
    }
    let home = paths::home_dir();
    vec![
        home.join(".local/share/applications"),
        std::path::PathBuf::from("/usr/share/applications"),
        std::path::PathBuf::from("/var/lib/flatpak/exports/share/applications"),
    ]
}

/// Build the icon index ONCE on a background thread: one walk of each
/// icon root plus one pass over .desktop files, producing slug -> path.
/// v1.1.3 instead re-walked every root (and re-parsed every .desktop
/// file) per missing title, on the UI thread, ~1.6s after opening --
/// on a 2-core Pentium that was a minutes-long frozen frame at ~92% CPU.
fn build_icon_index() -> HashMap<String, std::path::PathBuf> {
    build_icon_index_from(&icon_roots(), &desktop_dirs())
}

fn build_icon_index_from(
    roots: &[std::path::PathBuf],
    app_dirs: &[std::path::PathBuf],
) -> HashMap<String, std::path::PathBuf> {
    // stem -> (score, path); prefer ~64px, then larger, then smaller.
    let mut best: HashMap<String, (i64, std::path::PathBuf)> = HashMap::new();
    let mut visited: usize = 0;
    for root in roots {
        // Iterative walk, bounded, no symlinked-dir following (loops).
        let mut stack: Vec<(std::path::PathBuf, usize)> = vec![(root.clone(), 0)];
        while let Some((dir, depth)) = stack.pop() {
            if depth > 6 || visited > 300_000 {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                visited += 1;
                if visited > 300_000 {
                    break;
                }
                let path = entry.path();
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    stack.push((path, depth + 1));
                } else if path
                    .extension()
                    .map(|e| e.eq_ignore_ascii_case("png"))
                    .unwrap_or(false)
                {
                    // Only app icons: inside an "apps" dir, or loose in
                    // a pixmaps-style root (depth 0). Skips the huge
                    // actions/places/status subtrees entirely.
                    let in_apps = dir.file_name().map(|n| n == "apps").unwrap_or(false);
                    if !in_apps && depth > 0 {
                        continue;
                    }
                    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    // Size hint from a numeric ancestor (e.g. 64x64).
                    let mut score: i64 = 0;
                    for part in path.components() {
                        if let Some(text) = part.as_os_str().to_str() {
                            if let Some((w, _)) = text.split_once('x') {
                                if let Ok(size) = w.parse::<i64>() {
                                    score = -((size - 64).abs());
                                }
                            }
                        }
                    }
                    for key in [
                        stem.to_lowercase(),
                        slugify(stem),
                        slugify(stem).replace('-', ""),
                    ] {
                        if key.is_empty() {
                            continue;
                        }
                        match best.get(&key) {
                            Some((existing, _)) if *existing >= score => {}
                            _ => {
                                best.insert(key, (score, path.clone()));
                            }
                        }
                    }
                }
            }
        }
    }
    let mut index: HashMap<String, std::path::PathBuf> =
        best.into_iter().map(|(k, (_, v))| (k, v)).collect();

    // One .desktop pass: Name= slug -> Icon= resolved via the index
    // (or an absolute path). First definition wins.
    for dir in app_dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.extension().map(|e| e == "desktop").unwrap_or(false) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let mut name = None;
            let mut icon = None;
            for line in text.lines() {
                if name.is_none() {
                    if let Some(v) = line.strip_prefix("Name=") {
                        name = Some(v.trim().to_string());
                    }
                }
                if icon.is_none() {
                    if let Some(v) = line.strip_prefix("Icon=") {
                        icon = Some(v.trim().to_string());
                    }
                }
            }
            if let (Some(name), Some(icon)) = (name, icon) {
                let key = slugify(&name);
                if key.is_empty() || index.contains_key(&key) {
                    continue;
                }
                let icon_path = std::path::PathBuf::from(&icon);
                if icon_path.is_absolute() && icon_path.is_file() {
                    index.insert(key, icon_path);
                } else if let Some(found) = index
                    .get(&icon.to_lowercase())
                    .or_else(|| index.get(&slugify(&icon)))
                    .cloned()
                {
                    index.insert(key, found);
                }
            }
        }
    }
    index
}

/// Log the GL vendor/renderer/version actually in use, so a
/// "never opened" or garbled-window report from old hardware
/// (e.g. Intel Ironlake, OpenGL 2.1) names the driver involved.
fn log_gl_info(cc: &eframe::CreationContext<'_>) -> bool {
    let mut software = software_render_env();
    if let Some(gl) = &cc.gl {
        use eframe::egui_glow::glow::HasContext as _;
        let (vendor, renderer, version) = unsafe {
            (
                gl.get_parameter_string(eframe::egui_glow::glow::VENDOR),
                gl.get_parameter_string(eframe::egui_glow::glow::RENDERER),
                gl.get_parameter_string(eframe::egui_glow::glow::VERSION),
            )
        };
        paths::log_startup(&format!(
            "GL vendor={vendor} renderer={renderer} version={version}"
        ));
        write_launch_marker("gl-alive");
        if renderer.to_lowercase().contains("llvmpipe")
            || renderer.to_lowercase().contains("softpipe")
            || renderer.to_lowercase().contains("swiftshader")
        {
            software = true;
            paths::log_startup("software GL renderer detected; low-CPU UI mode");
        }
    } else {
        paths::log_startup("GL context unavailable in creation callback");
    }
    software
}

pub fn run_gui() -> Result<(), String> {
    // Startup diagnostics: every stage lands in
    // ~/.local/state/pacify/startup.log so a "never opened" report names
    // the failing stage instead of guessing. Panics are logged too (a
    // desktop-menu launch has no terminal to show them).
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        paths::log_startup(&format!("PANIC: {info}"));
        default_hook(info);
    }));
    paths::log_startup("gui launch requested");
    #[cfg(unix)]
    {
        // The UI must never run as root, exactly as in Python.
        if unsafe { libc_geteuid() } == 0 {
            paths::log_startup("refusing to run as root");
            return Err(
                "Pacify must not be run as root. Start it as your desktop user; \
                 system package changes will request authorization when needed."
                    .to_string(),
            );
        }
    }
    let make_options = |software: bool| {
        let (size, min_size) = if software || software_render_env() {
            ([960.0, 640.0], [720.0, 500.0])
        } else {
            ([1080.0, 730.0], [760.0, 540.0])
        };
        let mut options = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_title("Pacify")
                .with_app_id("pacify")
                .with_inner_size(size)
                .with_min_inner_size(min_size)
                .with_visible(true)
                .with_decorations(true)
                .with_transparent(false)
                .with_resizable(true)
                .with_active(true),
            centered: true,
            persist_window: false,
            ..Default::default()
        };
        // NOTE: never HardwareAcceleration::Off here. It finds no glutin
        // config at all on Mesa/Xvfb and old Intel (proven in VM profile);
        // software rendering is llvmpipe via LIBGL_ALWAYS_SOFTWARE=1
        // through the normal path, plus low-CPU UI mode in the app.
        let _ = software;
        options
    };
    // The launcher wrapper sets PACIFY_SOFTWARE_RENDER=1 on its retry
    // (and users can set it manually on old-GL machines).
    let force_software = std::env::var("PACIFY_SOFTWARE_RENDER")
        .map(|v| v == "1")
        .unwrap_or(false);
    if force_software {
        paths::log_startup("PACIFY_SOFTWARE_RENDER=1: software rendering from the start");
        return eframe::run_native(
            "Pacify",
            make_options(true),
            Box::new(|cc| {
                let software = log_gl_info(cc);
                Ok(Box::new(PacifyApp::with_software_render(software)))
            }),
        )
        .map_err(|e| {
            paths::log_startup(&format!("software-render launch failed: {e}"));
            format!("{e} (see {})", paths::startup_log_path().display())
        });
    }
    paths::log_startup("calling run_native (hardware rendering)");
    match eframe::run_native(
        "Pacify",
        make_options(false),
        Box::new(|cc| {
            let software = log_gl_info(cc);
            Ok(Box::new(PacifyApp::with_software_render(software)))
        }),
    ) {
        Ok(()) => {
            paths::log_startup("gui exited normally");
            Ok(())
        }
        Err(error) => {
            // Old-Intel insurance: if GL context creation fails, retry once
            // with software rendering instead of dying invisibly.
            paths::log_startup(&format!(
                "run_native failed ({error}); retrying with software rendering"
            ));
            eframe::run_native(
                "Pacify",
                make_options(true),
                Box::new(|cc| {
                    let software = log_gl_info(cc);
                    Ok(Box::new(PacifyApp::with_software_render(software)))
                }),
            )
            .map_err(|e| {
                paths::log_startup(&format!("software-render retry also failed: {e}"));
                format!("{e} (see {})", paths::startup_log_path().display())
            })
        }
    }
}

#[cfg(unix)]
unsafe fn libc_geteuid() -> u32 {
    extern "C" {
        fn geteuid() -> u32;
    }
    geteuid()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(name: &str, manager_index: usize) -> Candidate {
        Candidate {
            package: Package::new("APT", name),
            manager_index,
            installed: false,
        }
    }

    #[test]
    fn icon_index_is_built_once_from_a_fake_tree() {
        let base =
            std::env::temp_dir().join(format!("pacify-icon-index-test-{}", std::process::id()));
        let apps = base.join("icons/hicolor/64x64/apps");
        let actions = base.join("icons/hicolor/64x64/actions");
        let desktop = base.join("applications");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::create_dir_all(&actions).unwrap();
        std::fs::create_dir_all(&desktop).unwrap();
        std::fs::write(apps.join("firefox.png"), b"x").unwrap();
        std::fs::write(apps.join("org.mozilla.firefox.png"), b"x").unwrap();
        std::fs::write(actions.join("document-open.png"), b"x").unwrap();
        std::fs::write(
            desktop.join("code.desktop"),
            "[Desktop Entry]\nName=Visual Studio Code\nIcon=vscode\n",
        )
        .unwrap();
        std::fs::write(apps.join("vscode.png"), b"x").unwrap();
        let index = build_icon_index_from(&[base.join("icons")], &[desktop]);
        assert!(index.contains_key("firefox"));
        assert!(index.contains_key("visual-studio-code"));
        // Non-apps subtrees are not indexed.
        assert!(!index.contains_key("document-open"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn grouping_is_case_insensitive_and_ordered() {
        let groups = group_candidates(vec![
            candidate("Firefox", 0),
            candidate("vlc", 0),
            candidate("firefox", 1),
        ]);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].title, "Firefox");
        assert_eq!(groups[0].candidates.len(), 2);
        assert_eq!(groups[1].title, "vlc");
    }
}

use gtk4 as gtk;
use gtk::prelude::*;
use gtk4_layer_shell::{KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::env;
use std::fs;
use std::io::{self, Read};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::thread;

const MAX_TRAY: usize = 100;
const MAX_RECENTS: usize = 30;
const SEARCH_LIMIT: usize = 80;
// Emojis newer than your installed font show as empty boxes. If you see any, lower this.
const MAX_UNICODE: emojis::UnicodeVersion = emojis::UnicodeVersion::new(17, 0);

enum AppCommand {
    Toggle,
    Stop,
}

#[derive(Clone, Copy)]
enum Category {
    Recent,
    Group(emojis::Group),
}

// (icon in the row, tooltip, what it shows)
const CATEGORIES: [(&str, &str, Category); 10] = [
    ("↺", "Recent", Category::Recent),
    ("😃", "Smileys & Emotion", Category::Group(emojis::Group::SmileysAndEmotion)),
    ("👋", "People & Body", Category::Group(emojis::Group::PeopleAndBody)),
    ("🐶", "Animals & Nature", Category::Group(emojis::Group::AnimalsAndNature)),
    ("🍑", "Food & Drink", Category::Group(emojis::Group::FoodAndDrink)),
    ("✈️", "Travel & Places", Category::Group(emojis::Group::TravelAndPlaces)),
    ("🎉", "Activities", Category::Group(emojis::Group::Activities)),
    ("📌", "Objects", Category::Group(emojis::Group::Objects)),
    ("🔴", "Symbols", Category::Group(emojis::Group::Symbols)),
    ("🚩", "Flags", Category::Group(emojis::Group::Flags)),
];
// ---------- settings (~/.config/bloop/config.toml) ----------

const DEFAULT_CONFIG: &str = r#"# Bloop settings. Changes apply the next time you open Bloop.

# Skin tone for emojis that support one:
# default, light, medium-light, medium, medium-dark, dark
skin_tone = "default"

# Theme: a built-in (dark, light) or a file in ~/.config/bloop/themes/<name>.toml
theme = "dark"
"#;

// Built-in themes live inside the binary, in the same format as user theme files
const THEME_DARK: &str = include_str!("themes/dark.toml");
const THEME_LIGHT: &str = include_str!("themes/light.toml");

#[derive(serde::Deserialize, Clone, Copy, Default, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum ToneSetting {
    #[default]
    Default,
    Light,
    MediumLight,
    Medium,
    MediumDark,
    Dark,
}

impl ToneSetting {
    fn to_skin_tone(self) -> emojis::SkinTone {
        match self {
            ToneSetting::Default => emojis::SkinTone::Default,
            ToneSetting::Light => emojis::SkinTone::Light,
            ToneSetting::MediumLight => emojis::SkinTone::MediumLight,
            ToneSetting::Medium => emojis::SkinTone::Medium,
            ToneSetting::MediumDark => emojis::SkinTone::MediumDark,
            ToneSetting::Dark => emojis::SkinTone::Dark,
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(default)]
struct Config {
    skin_tone: ToneSetting,
    theme: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            skin_tone: ToneSetting::default(),
            theme: "dark".to_string(),
        }
    }
}

fn config_dir() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("bloop"))
}

fn config_path() -> Option<PathBuf> {
    Some(config_dir()?.join("config.toml"))
}

// A missing or broken file just means default settings
fn load_config() -> Config {
    let Some(path) = config_path() else {
        return Config::default();
    };
    let Ok(text) = fs::read_to_string(&path) else {
        return Config::default();
    };
    match toml::from_str::<Config>(&text) {
        Ok(config) => config,
        Err(e) => {
            eprintln!("Bad config {}: {e}", path.display());
            Config::default()
        }
    }
}

// Write a commented starter file the first time, so there's something to edit
fn ensure_config_file() {
    let Some(path) = config_path() else {
        return;
    };
    if path.exists() {
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(path, DEFAULT_CONFIG);
}

// First run: put the built-in themes in the themes folder as editable examples
fn ensure_themes_dir() {
    let Some(dir) = config_dir().map(|d| d.join("themes")) else {
        return;
    };
    if dir.exists() {
        return;
    }
    if fs::create_dir_all(&dir).is_ok() {
        let _ = fs::write(dir.join("dark.toml"), THEME_DARK);
        let _ = fs::write(dir.join("light.toml"), THEME_LIGHT);
    }
}

// Your file in the themes folder wins; otherwise use a built-in
fn theme_text(name: &str) -> Option<String> {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.starts_with('.') {
        return None;
    }
    if let Some(dir) = config_dir() {
        let path = dir.join("themes").join(format!("{name}.toml"));
        if let Ok(text) = fs::read_to_string(path) {
            return Some(text);
        }
    }
    match name {
        "dark" => Some(THEME_DARK.to_string()),
        "light" => Some(THEME_LIGHT.to_string()),
        _ => None,
    }
}

// Turn a theme file (key = "value" lines) into CSS variables on the window
fn theme_to_css(text: &str) -> String {
    let Ok(table) = toml::from_str::<std::collections::BTreeMap<String, String>>(text) else {
        eprintln!("Bad theme file: expected key = \"value\" lines");
        return String::new();
    };

    let mut css = String::from("window.bloop {\n");
    for (key, value) in table {
        let key_ok = !key.is_empty()
            && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        let value_ok = !value.contains(|c: char| matches!(c, ';' | '{' | '}'));
        if key_ok && value_ok {
            css.push_str(&format!("  --{key}: {value};\n"));
        }
    }
    css.push_str("}\n");
    css
}

fn theme_css_for(name: &str) -> String {
    match theme_text(name) {
        Some(text) => theme_to_css(&text),
        None => {
            eprintln!("Unknown theme \"{name}\", using the default colors");
            String::new()
        }
    }
}

fn read_user_css() -> String {
    config_dir()
        .and_then(|d| fs::read_to_string(d.join("style.css")).ok())
        .unwrap_or_default()
}

fn acquire_instance() -> io::Result<Option<(UnixListener, PathBuf)>> {
    let runtime_dir = env::var_os("XDG_RUNTIME_DIR")
        .ok_or_else(|| io::Error::new(
            io::ErrorKind::NotFound,
            "XDG_RUNTIME_DIR is not set",
        ))?;

    let socket_path = PathBuf::from(runtime_dir).join("bloop.sock");

    match UnixListener::bind(&socket_path) {
        Ok(listener) => Ok(Some((listener, socket_path))),

        Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
            // If another instance responds, it's already running.
            if UnixStream::connect(&socket_path).is_ok() {
                println!("Bloop is already running.");
                return Ok(None);
            }

            // No process is listening: probably a stale socket.
            fs::remove_file(&socket_path)?;

            let listener = UnixListener::bind(&socket_path)?;
            Ok(Some((listener, socket_path)))
        }

        Err(e) => Err(e),
    }
}

fn send_command(command: &str) -> io::Result<()> {
    let runtime_dir = env::var_os("XDG_RUNTIME_DIR")
        .ok_or_else(|| io::Error::new(
            io::ErrorKind::NotFound,
            "XDG_RUNTIME_DIR is not set",
        ))?;

    let socket_path = PathBuf::from(runtime_dir).join("bloop.sock");

    let mut stream = UnixStream::connect(socket_path)?;
    use std::io::Write;
    stream.write_all(command.as_bytes())?;

    Ok(())
}

fn start_instance() -> io::Result<bool> {
    let runtime_dir = env::var_os("XDG_RUNTIME_DIR")
        .ok_or_else(|| io::Error::new(
            io::ErrorKind::NotFound,
            "XDG_RUNTIME_DIR is not set",
        ))?;

    let socket_path = PathBuf::from(runtime_dir).join("bloop.sock");

    // Check whether Bloop is already running.
    if UnixStream::connect(&socket_path).is_ok() {
        return Ok(false);
    }

    // Launch another copy of ourselves without keeping the terminal attached.
    Command::new(env::current_exe()?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;

    Ok(true)
}

fn main() -> gtk::glib::ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if let Some(command) = args.first() {
        match command.as_str() {
            "start" => {
                match start_instance() {
                    Ok(true) => println!("Bloop started."),
                    Ok(false) => println!("Bloop is already running."),
                    Err(e) => {
                        eprintln!("Failed to start Bloop: {e}");
                        return gtk::glib::ExitCode::FAILURE;
                    }
                }
                return gtk::glib::ExitCode::SUCCESS;
            }
            "toggle" => {
                if let Err(e) = send_command("toggle") {
                    eprintln!("Failed to toggle Bloop: {e}");
                    return gtk::glib::ExitCode::FAILURE;
                }
                return gtk::glib::ExitCode::SUCCESS;
            }
            "stop" => {
                if let Err(e) = send_command("stop") {
                    eprintln!("Failed to stop Bloop: {e}");
                    return gtk::glib::ExitCode::FAILURE;
                }

                println!("Bloop stopped.");
                return gtk::glib::ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("Unknown command: {command}");
                eprintln!("Usage: bloop [start|toggle|stop]");
                return gtk::glib::ExitCode::FAILURE;
            }
        }
    }
    let (listener, socket_path) = match acquire_instance() {
        Ok(Some(instance)) => instance,
        Ok(None) => return gtk::glib::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Failed to start Bloop: {e}");
            return gtk::glib::ExitCode::FAILURE;
        }
    };

    // Keep accepting connections so the socket backlog doesn't fill up.
    let (command_tx, command_rx) = async_channel::unbounded::<AppCommand>();
    let listener_thread = match listener.try_clone() {
        Ok(listener) => thread::spawn(move || {
            for connection in listener.incoming() {
                match connection {
                    Ok(mut stream) => {
                        let mut command = String::new();

                        if stream.read_to_string(&mut command).is_ok() {
                            let app_command = match command.trim() {
                                "toggle" => Some(AppCommand::Toggle),
                                "stop" => Some(AppCommand::Stop),
                                _ => None,
                            };

                            if let Some(cmd) = app_command {
                                let _ = command_tx.send_blocking(cmd);
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!("Socket error: {e}");
                        break;
                    }
                }
            }
        }),
        Err(e) => {
            eprintln!("Failed to initialize socket listener: {e}");
            let _ = fs::remove_file(&socket_path);
            return gtk::glib::ExitCode::FAILURE;
        }
    };

    let app = gtk::Application::builder()
        .application_id("local.bloop")
        .build();

    app.connect_activate(move |app| {
        if let Some(window) = app.windows().first() {
            window.present();
        } else {
            build_ui(app, command_rx.clone());
        }
    });
    let exit_code = app.run();

    drop(listener);
    drop(listener_thread);
    let _ = fs::remove_file(socket_path);

    exit_code
}

// The CSS providers that can change while Bloop runs
struct Styles {
    theme: gtk::CssProvider,
    user: gtk::CssProvider,
    theme_css: String,
    user_css: String,
}

impl Styles {
    // Re-read the theme and style.css; only reload what actually changed
    fn reload(&mut self, theme_name: &str) {
        let theme_css = theme_css_for(theme_name);
        if theme_css != self.theme_css {
            self.theme.load_from_data(&theme_css);
            self.theme_css = theme_css;
        }

        let user_css = read_user_css();
        if user_css != self.user_css {
            self.user.load_from_data(&user_css);
            self.user_css = user_css;
        }
    }
}

fn load_css(config: &Config) -> Styles {
    // Pin GTK's built-in theme so the global theme doesn't leak in
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_theme_name(Some("Default"));
    }

    let display = gtk::gdk::Display::default().expect("no display");

    // 1. Base: layout, shapes and fallback colors, baked into the binary
    let base = gtk::CssProvider::new();
    base.load_from_data(include_str!("style.css"));
    gtk::style_context_add_provider_for_display(
        &display,
        &base,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    // 2. Theme colors (a built-in or a file from ~/.config/bloop/themes/)
    let theme = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(
        &display,
        &theme,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
    );

    // 3. Your own style.css, loaded last so it wins
    let user = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(
        &display,
        &user,
        gtk::STYLE_PROVIDER_PRIORITY_USER,
    );

    let mut styles = Styles {
        theme,
        user,
        theme_css: String::new(),
        user_css: String::new(),
    };
    styles.reload(&config.theme);
    styles
}

// Copy text, then paste it into whichever window gets focus back
fn paste(text: &str) {
    let _ = Command::new("wl-copy").arg(text).status();

    // Detached, so it survives Bloop closing. The delay lets focus return first.
    let _ = Command::new("sh")
        .args(["-c", "sleep 0.15; wtype -M ctrl v -m ctrl"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

// ---------- emoji grid ----------

fn supported(e: &emojis::Emoji) -> bool {
    e.unicode_version() <= MAX_UNICODE
}

fn add_emoji(flow: &gtk::FlowBox, text: &str) {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("bloop-emoji");
    flow.insert(&label, -1);
}

// Apply the chosen skin tone (emojis without tones stay as they are)
fn with_tone(e: &'static emojis::Emoji, tone: emojis::SkinTone) -> &'static emojis::Emoji {
    e.with_skin_tone(tone).unwrap_or(e)
}

// Fill the grid: search results if there's a query, otherwise the selected category
fn populate(
    flow: &gtk::FlowBox,
    query: &str,
    category: Category,
    recents: &[String],
    tone: emojis::SkinTone,
) {
    while let Some(child) = flow.first_child() {
        flow.remove(&child);
    }

    let q = query.trim().to_lowercase();
    if !q.is_empty() {
        for e in emojis::iter()
            .filter(|e| supported(e))
            .filter(|e| e.name().contains(&q))
            .take(SEARCH_LIMIT)
        {
            add_emoji(flow, with_tone(e, tone).as_str());
        }
    } else {
        match category {
            Category::Recent => {
                for s in recents {
                    add_emoji(flow, s);
                }
            }
            Category::Group(g) => {
                for e in g.emojis().filter(|e| supported(e)) {
                    add_emoji(flow, with_tone(e, tone).as_str());
                }
            }
        }
    }
}

// ---------- recents (saved to ~/.local/share/bloop/recents.txt) ----------

fn recents_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("bloop").join("recents.txt"))
}

fn load_recents() -> Vec<String> {
    let Some(path) = recents_path() else {
        return Vec::new();
    };
    fs::read_to_string(path)
        .map(|text| {
            text.lines()
                .filter(|l| !l.is_empty())
                .take(MAX_RECENTS)
                .map(String::from)
                .collect::<Vec<String>>()
        })
        .unwrap_or_default()
}

fn save_recents(items: &[String]) {
    let Some(path) = recents_path() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(path, items.join("\n"));
}

// Move these emojis to the front of the recents list and save it
fn record_recents(recents: &RefCell<Vec<String>>, used: &[String]) {
    let mut list = recents.borrow_mut();
    for emoji in used {
        list.retain(|e| e != emoji);
        list.insert(0, emoji.clone());
    }
    list.truncate(MAX_RECENTS);
    save_recents(&list);
}

// ---------- the strip at the bottom ----------

// Redraw the strip; it's hidden while empty
fn refresh_tray(
    tray_flow: &gtk::FlowBox,
    tray_scroller: &gtk::ScrolledWindow,
    tray_row: &gtk::Box,
    tray_count: &gtk::Label,
    items: &[String],
) {
    while let Some(child) = tray_flow.first_child() {
        tray_flow.remove(&child);
    }

    for (index, item) in items.iter().enumerate() {
        let label = gtk::Label::new(Some(item.as_str()));
        label.add_css_class("bloop-tray-emoji");
        label.set_focusable(false);
        tray_flow.insert(&label, -1);
        if let Some(child) = tray_flow.child_at_index(index as i32) {
            child.set_focusable(false);
        }
    }

    tray_count.set_text(&format!("{}/{}", items.len(), MAX_TRAY));
    tray_row.set_visible(!items.is_empty());

    // Wait until GTK has laid out the newly added row, then reveal the bottom.
    let adjustment = tray_scroller.vadjustment();
    gtk::glib::idle_add_local_once(move || {
        let bottom = (adjustment.upper() - adjustment.page_size()).max(0.0);
        adjustment.set_value(bottom);
    });
}

// The emoji currently under keyboard focus in the grid, if any
fn focused_emoji(flow: &gtk::FlowBox) -> Option<String> {
    flow.focus_child()
        .and_downcast::<gtk::FlowBoxChild>()
        .and_then(|c| c.child())
        .and_downcast::<gtk::Label>()
        .map(|l| l.text().to_string())
}

// ---------- grid + category row state ----------

#[derive(Clone)]
struct View {
    flow: gtk::FlowBox,
    scroller: gtk::ScrolledWindow,
    search: gtk::SearchEntry,
    cells: Rc<Vec<gtk::Label>>,
    current: Rc<Cell<usize>>,
    recents: Rc<RefCell<Vec<String>>>,
    tone: Rc<Cell<emojis::SkinTone>>,
    styles: Rc<RefCell<Styles>>,
}

impl View {
    // Redraw the category highlight and the grid from the current state
    fn refresh(&self) {
        let query = self.search.text();
        let searching = !query.trim().is_empty();
        let index = self.current.get();

        // While searching, no category is highlighted
        for (i, cell) in self.cells.iter().enumerate() {
            if i == index && !searching {
                cell.add_css_class("bloop-cat-active");
            } else {
                cell.remove_css_class("bloop-cat-active");
            }
        }

        populate(
            &self.flow,
            &query,
            CATEGORIES[index].2,
            &self.recents.borrow(),
            self.tone.get(),
        );
        self.scroller.vadjustment().set_value(0.0);
    }

    // Switch category (this also clears any search)
    fn select(&self, index: usize) {
        self.current.set(index);
        if !self.search.text().is_empty() {
            self.search.set_text("");
        }
        self.refresh();
    }

    // Alt+Left / Alt+Right: move through the row, wrapping around
    fn step(&self, delta: i32) {
        let n = CATEGORIES.len() as i32;
        let next = (self.current.get() as i32 + delta).rem_euclid(n) as usize;
        self.select(next);
    }

    // Back to the opening state: Recent if there is any, otherwise Smileys
    fn reset(&self) {
        let start = if self.recents.borrow().is_empty() { 1 } else { 0 };
        self.current.set(start);
        self.search.set_text("");
        self.refresh();
    }

    // Re-read config.toml: restyle if the theme changed, redraw if the skin tone changed
    fn reload_config(&self) {
        let config = load_config();
        self.styles.borrow_mut().reload(&config.theme);

        let tone = config.skin_tone.to_skin_tone();
        if tone != self.tone.get() {
            self.tone.set(tone);
            self.refresh();
        }
    }
}

fn build_ui(app: &gtk::Application, command_rx: async_channel::Receiver<AppCommand>) {
    ensure_config_file();
    ensure_themes_dir();
    let config = load_config();
    let styles = Rc::new(RefCell::new(load_css(&config)));

    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .default_width(650)
        .default_height(450)
        .build();
    window.add_css_class("bloop");

    window.init_layer_shell();
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::Exclusive);

    // Emojis collected with Shift+Enter
    let tray: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    // Most recently pasted emojis, newest first (saved to disk)
    let recents: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(load_recents()));

    let search = gtk::SearchEntry::builder()
        .placeholder_text("Search emoji…")
        .build();
    search.add_css_class("bloop-search");

    // Category row: not keyboard-focusable, mouse click or Alt+Left/Right
    let cat_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    cat_row.set_homogeneous(true);
    cat_row.add_css_class("bloop-cats");
    let mut cell_list: Vec<gtk::Label> = Vec::new();
    for (icon, name, _) in CATEGORIES.iter() {
        let cell = gtk::Label::new(Some(*icon));
        cell.add_css_class("bloop-cat");
        cell.set_tooltip_text(Some(*name));
        cell.set_focusable(false);
        cat_row.append(&cell);
        cell_list.push(cell);
    }

    let flow = gtk::FlowBox::new();
    flow.add_css_class("bloop-grid");
    flow.set_valign(gtk::Align::Start);
    flow.set_max_children_per_line(10);
    flow.set_homogeneous(true);

    let scroller = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&flow)
        .build();
    scroller.set_overlay_scrolling(false);

    let start = if recents.borrow().is_empty() { 1 } else { 0 };
    let view = View {
        flow: flow.clone(),
        scroller: scroller.clone(),
        search: search.clone(),
        cells: Rc::new(cell_list),
        current: Rc::new(Cell::new(start)),
        recents: recents.clone(),
        tone: Rc::new(Cell::new(config.skin_tone.to_skin_tone())),
        styles: styles.clone(),
    };
    view.refresh();

    // Clicking a category cell switches to it
    for (i, cell) in view.cells.iter().enumerate() {
        let click = gtk::GestureClick::new();
        let view_c = view.clone();
        click.connect_released(move |_, _, _, _| view_c.select(i));
        cell.add_controller(click);
    }

    // The strip at the bottom (hidden until the first Shift+Enter)
    let tray_flow = gtk::FlowBox::new();
    tray_flow.set_valign(gtk::Align::Start);
    tray_flow.set_homogeneous(true);
    tray_flow.set_max_children_per_line(18);
    // The strip remains clickable, but can never take keyboard focus.
    tray_flow.set_focusable(false);

    let tray_scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .max_content_height(108)
        .propagate_natural_height(true)
        .overlay_scrolling(false)
        .child(&tray_flow)
        .build();
    tray_scroller.add_css_class("bloop-tray");

    // Keep the counter pinned to the far right, outside the scrollable emoji strip.
    let tray_count = gtk::Label::new(Some("0/100"));
    tray_count.add_css_class("bloop-tray-count");
    tray_count.set_focusable(false);
    tray_count.set_valign(gtk::Align::Center);
    tray_count.set_width_chars(7); // Reserve the width needed for "100/100".
    tray_count.set_xalign(1.0);

    let tray_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    tray_row.append(&tray_scroller);
    tray_scroller.set_hexpand(true);
    tray_row.append(&tray_count);
    tray_row.set_visible(false);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
    root.set_margin_top(12);
    root.set_margin_bottom(12);
    root.set_margin_start(12);
    root.set_margin_end(12);
    root.append(&search);
    root.append(&cat_row);
    root.append(&scroller);
    root.append(&tray_row);
    window.set_child(Some(&root));

    // Re-filter the grid as you type
    let view_s = view.clone();
    search.connect_search_changed(move |_| view_s.refresh());

    // Clicking an emoji in the grid pastes just that one and hides
    let win_for_pick = window.clone();
    let recents_for_pick = recents.clone();
    flow.connect_child_activated(move |_, child| {
        if let Some(label) = child.child().and_downcast::<gtk::Label>() {
            let emoji = label.text().to_string();
            record_recents(&recents_for_pick, &[emoji.clone()]);
            paste(&emoji);
            win_for_pick.set_visible(false);
        }
    });

    // Clicking an emoji in the strip removes it
    let tray_for_click = tray.clone();
    let tray_scroller_for_click = tray_scroller.clone();
    let tray_row_for_click = tray_row.clone();
    let tray_count_for_click = tray_count.clone();
    tray_flow.connect_child_activated(move |fb, child| {
        let idx = child.index();
        let mut items = tray_for_click.borrow_mut();
        if idx >= 0 && (idx as usize) < items.len() {
            items.remove(idx as usize);
            refresh_tray(
                fb,
                &tray_scroller_for_click,
                &tray_row_for_click,
                &tray_count_for_click,
                &items,
            );
        }
    });

    // Window-level keys
    let key = gtk::EventControllerKey::new();
    key.set_propagation_phase(gtk::PropagationPhase::Capture);
    let win = window.clone();
    let search_k = search.clone();
    let flow_k = flow.clone();
    let view_k = view.clone();
    let recents_k = recents.clone();
    let tray_k = tray.clone();
    let tray_flow_k = tray_flow.clone();
    let tray_scroller_k = tray_scroller.clone();
    let tray_row_k = tray_row.clone();
    let tray_count_k = tray_count.clone();
    key.connect_key_pressed(move |_, keyval, _, state| {
        // Esc hides (and the strip is thrown away)
        if keyval == gtk::gdk::Key::Escape {
            win.set_visible(false);
            return gtk::glib::Propagation::Stop;
        }

        // Alt+Left / Alt+Right switch category
        if state.contains(gtk::gdk::ModifierType::ALT_MASK) {
            if keyval == gtk::gdk::Key::Left {
                view_k.step(-1);
                return gtk::glib::Propagation::Stop;
            }
            if keyval == gtk::gdk::Key::Right {
                view_k.step(1);
                return gtk::glib::Propagation::Stop;
            }
        }

        let is_enter = keyval == gtk::gdk::Key::Return || keyval == gtk::gdk::Key::KP_Enter;
        if is_enter {
            // Shift+Enter on a grid emoji: add it to the strip
            if state.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
                if let Some(emoji) = focused_emoji(&flow_k) {
                    let mut items = tray_k.borrow_mut();
                    if items.len() < MAX_TRAY {
                        items.push(emoji);
                        refresh_tray(
                            &tray_flow_k,
                            &tray_scroller_k,
                            &tray_row_k,
                            &tray_count_k,
                            &items,
                        );
                    }
                }
                return gtk::glib::Propagation::Stop;
            }

            // Plain Enter with a non-empty strip: paste the whole strip
            let items = tray_k.borrow().clone();
            if !items.is_empty() {
                record_recents(&recents_k, &items);
                paste(&items.concat());
                win.set_visible(false);
                return gtk::glib::Propagation::Stop;
            }
            // Empty strip: fall through, Enter on a grid emoji pastes that one
        }

        // Backspace on an empty search box removes the last emoji from the strip
        if keyval == gtk::gdk::Key::BackSpace && search_k.text().is_empty() {
            let mut items = tray_k.borrow_mut();
            if !items.is_empty() {
                items.pop();
                refresh_tray(
                    &tray_flow_k,
                    &tray_scroller_k,
                    &tray_row_k,
                    &tray_count_k,
                    &items,
                );
                return gtk::glib::Propagation::Stop;
            }
        }

        // Typing or Backspace while on the grid jumps back to the search box
        if flow_k.focus_child().is_some() {
            let is_backspace = keyval == gtk::gdk::Key::BackSpace;
            let typed = keyval
                .to_unicode()
                .filter(|c| !c.is_control() && *c != ' ')
                .filter(|_| {
                    !state.intersects(
                        gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::ALT_MASK,
                    )
                });

            if is_backspace || typed.is_some() {
                search_k.grab_focus();

                let len = search_k.text().chars().count() as i32;
                if let Some(c) = typed {
                    let mut pos = len;
                    search_k.insert_text(&c.to_string(), &mut pos);
                } else if len > 0 {
                    search_k.delete_text(len - 1, len);
                }
                search_k.set_position(-1);
                return gtk::glib::Propagation::Stop;
            }
        }

        gtk::glib::Propagation::Proceed
    });
    window.add_controller(key);

    // Up arrow on the grid's first row goes back to the search box
    let up_key = gtk::EventControllerKey::new();
    up_key.set_propagation_phase(gtk::PropagationPhase::Capture);
    let search_for_up = search.clone();
    let flow_for_up = flow.clone();
    up_key.connect_key_pressed(move |_, keyval, _, _| {
        if keyval == gtk::gdk::Key::Up {
            if let (Some(focused), Some(first)) =
                (flow_for_up.focus_child(), flow_for_up.child_at_index(0))
            {
                let y = |w: &gtk::Widget| w.compute_bounds(&flow_for_up).map(|r| r.y());
                if let (Some(a), Some(b)) = (y(&focused), y(first.upcast_ref::<gtk::Widget>())) {
                    if (a - b).abs() < 1.0 {
                        search_for_up.grab_focus();
                        return gtk::glib::Propagation::Stop;
                    }
                }
            }
        }
        gtk::glib::Propagation::Proceed
    });
    flow.add_controller(up_key);

    // Every time the overlay hides, reset it so the next open starts clean
    let view_r = view.clone();
    let tray_r = tray.clone();
    let tray_flow_r = tray_flow.clone();
    let tray_scroller_r = tray_scroller.clone();
    let tray_row_r = tray_row.clone();
    let tray_count_r = tray_count.clone();
    window.connect_hide(move |_| {
        tray_r.borrow_mut().clear();
        refresh_tray(&tray_flow_r, &tray_scroller_r, &tray_row_r, &tray_count_r, &[]);
        view_r.reset();
    });

    let win_toggle = window.clone();
    let view_toggle = view.clone();
    let search_toggle = search.clone();
    let app_commands = app.clone();

    // Wakes only when a command actually arrives
    gtk::glib::spawn_future_local(async move {
        while let Ok(command) = command_rx.recv().await {
            match command {
                AppCommand::Toggle => {
                    if win_toggle.is_visible() {
                        win_toggle.set_visible(false);
                    } else {
                        view_toggle.reload_config();
                        win_toggle.present();
                        search_toggle.grab_focus();
                    }
                }
                AppCommand::Stop => {
                    app_commands.quit();
                    break;
                }
            }
        }
    });
    search.grab_focus();
}
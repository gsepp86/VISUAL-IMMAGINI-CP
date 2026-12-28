//! Visualizzatore Immagini CP
//! Lettore immagini opensource creato da Peppe CP in collaborazione con IA.

#![cfg_attr(all(not(debug_assertions), windows), windows_subsystem = "windows")]

mod i18n;
mod loader;
mod pdf;
mod print;
mod print_queue;
#[cfg(all(windows, feature = "wic"))]
mod wic;
mod share;
mod util;
#[cfg(any(windows, force_win_ffi))]
mod winprint;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use egui::{pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Shape, Stroke, Vec2};

const APP_NAME: &str = "Visualizzatore Immagini CP";
const ABOUT_TEXT: &str = "Lettore immagini opensource creato da Peppe CP in collaborazione con IA";
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Ingrandimento dell'interfaccia rispetto alle dimensioni native.
const UI_ZOOM: f32 = 1.08;
const TITLE_H: f32 = 40.0;
const STRIP_H: f32 = 100.0;
/// Larghezza riservata ai pulsanti a destra nella barra del titolo (strumenti + finestra).
const RIGHT_W: f32 = 7.0 * 32.0 + 16.0 + 3.0 * 46.0 + 24.0;

mod col {
    use egui::Color32;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// tema chiaro attivo (false = scuro, predefinito)
    static LIGHT: AtomicBool = AtomicBool::new(false);

    pub fn set_light(v: bool) {
        LIGHT.store(v, Ordering::Relaxed);
    }
    pub fn is_light() -> bool {
        LIGHT.load(Ordering::Relaxed)
    }
    fn pick(dark: (u8, u8, u8), light: (u8, u8, u8)) -> Color32 {
        let (r, g, b) = if is_light() { light } else { dark };
        Color32::from_rgb(r, g, b)
    }
    pub fn bg() -> Color32 {
        pick((22, 22, 24), (246, 246, 248))
    }
    pub fn bar() -> Color32 {
        pick((34, 35, 38), (226, 228, 233))
    }
    pub fn panel() -> Color32 {
        pick((42, 43, 47), (255, 255, 255))
    }
    pub fn tab_active() -> Color32 {
        pick((64, 66, 73), (255, 255, 255))
    }
    pub fn tab_hover() -> Color32 {
        pick((48, 50, 56), (232, 234, 239))
    }
    pub fn text() -> Color32 {
        pick((235, 236, 240), (28, 29, 33))
    }
    pub fn text_dim() -> Color32 {
        pick((160, 164, 172), (96, 100, 110))
    }
    pub fn accent() -> Color32 {
        pick((56, 160, 255), (0, 103, 192))
    }
    pub fn close_red() -> Color32 {
        Color32::from_rgb(232, 17, 35)
    }
}

// ---------------------------------------------------------------------------
// Dati
// ---------------------------------------------------------------------------

/// Una scheda = una cartella di immagini con un'immagine corrente e il suo stato di zoom.
struct Tab {
    files: Vec<PathBuf>,
    index: usize,
    /// true = adatta alla finestra
    fit: bool,
    /// pixel dell'immagine per pixel dello schermo (1.0 = 100%), valido se `fit` è false
    scale: f32,
    /// spostamento del centro dell'immagine rispetto al centro della vista (in punti)
    pan: Vec2,
}

impl Tab {
    fn current(&self) -> &Path {
        &self.files[self.index]
    }
    fn title(&self) -> String {
        self.current().file_name().and_then(|n| n.to_str()).unwrap_or(i18n::t("Immagine")).to_string()
    }
}

/// Texture di un'immagine: anteprima veloce e/o versione completa.
struct ImgTex {
    preview: Option<egui::TextureHandle>,
    full: Option<egui::TextureHandle>,
    orig: (u32, u32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Current,
    Folder,
    Tabs,
}

struct Running {
    rx: Receiver<print::Msg>,
    cancel: Arc<AtomicBool>,
    done: usize,
    total: usize,
    /// percorso del PDF in creazione (None = stampa su carta)
    pdf: Option<PathBuf>,
}

/// Regolazioni con cui sono state preparate le anteprime di stampa
/// (le anteprime si rifanno solo quando cambiano).
#[derive(Clone, Copy, PartialEq)]
struct PrintLook {
    brightness: f32,
    contrast: f32,
    saturation: f32,
    temperature: f32,
    red: f32,
    green: f32,
    blue: f32,
    invert: bool,
    color_mode: print::ColorMode,
}

struct PrintUi {
    open: bool,
    /// all'apertura: togli il fuoco rimasto dalla volta precedente
    kbd_reset: bool,
    scope: Scope,
    per_page: usize,
    orientation: print::Orientation,
    margin_mm: f32,
    gap_mm: f32,
    printers: Vec<String>,
    selected: usize,
    running: Option<Running>,
    message: String,
    photo: PhotoFmt,
    /// area stampabile della stampante selezionata (mm), per l'anteprima reale
    page_mm: (f32, f32),
    page_for: Option<String>,
    /// margine minimo non stampabile della stampante selezionata (mm)
    printer_margin_mm: f32,
    brightness: f32,
    contrast: f32,
    /// saturazione e temperatura colore (-1..1): contano solo con stampa a colori o automatica
    saturation: f32,
    temperature: f32,
    /// correzione dei singoli canali RGB (-1..1): 0 = com'è, -1 = canale spento
    red: f32,
    green: f32,
    blue: f32,
    /// stampa il negativo, vale anche per il bianco e nero
    invert: bool,
    /// colori, bianco e nero (scala di grigi) o automatico
    color_mode: print::ColorMode,
    /// l'utente ha scelto i colori: la scelta non va sovrascritta con quella del driver
    color_chosen: bool,
    /// fronte-retro: spento, lato lungo (orizzontale) o lato corto (verticale)
    duplex: print::Duplex,
    /// numero di copie da stampare
    copies: u32,
    /// valori con cui sono state preparate le anteprime
    tone_applied: Option<PrintLook>,
    /// copie della stessa foto nel foglio (1 = nessuna ripetizione)
    repeat: u32,
    /// dimensione personalizzata in cm (larghezza, altezza)
    custom_cm: (f32, f32),
    /// usa queste impostazioni come predefinite all'avvio
    use_defaults: bool,
    /// margine preso dalle predefinite: al primo rilevamento della stampante non va sovrascritto
    margin_locked: bool,
    /// poster su più fogli
    poster: bool,
    poster_cols: u32,
    poster_rows: u32,
    /// posizionamento manuale dell'immagine nel foglio (offset in mm dal margine, zoom)
    manual_place: bool,
    img_offset_mm: (f32, f32),
    img_zoom: f32,
    /// quarti di giro in più dell'immagine (solo con formato personalizzato e posizionamento manuale)
    img_turn: u8,
    /// chiude la finestra di stampa quando la stampa è finita
    auto_close: bool,
    /// ultime impostazioni predefinite viste (per scrivere su file solo le modifiche)
    saved_prefs: String,
}

impl PrintUi {
    /// Margine da applicare all'area stampabile: il margine è misurato dal bordo del foglio,
    /// e la stampante non stampa nei primi `printer_margin_mm` mm, che sono già esclusi.
    fn inner_margin_mm(&self) -> f32 {
        (self.margin_mm - self.printer_margin_mm).max(0.0)
    }

    /// Quarti di giro in più dell'immagine: solo con formato personalizzato,
    /// posizionamento manuale e una sola foto per pagina.
    fn image_turn(&self) -> u8 {
        if self.manual_place
            && self.photo == PhotoFmt::Custom
            && !self.poster
            && self.per_page == 1
            && self.repeat <= 1
        {
            self.img_turn % 4
        } else {
            0
        }
    }

    fn new() -> Self {
        PrintUi {
            open: false,
            kbd_reset: false,
            scope: Scope::Current,
            per_page: 1,
            copies: 1,
            orientation: print::Orientation::Auto,
            margin_mm: 10.0,
            gap_mm: 5.0,
            printers: Vec::new(),
            selected: 0,
            running: None,
            message: String::new(),
            photo: PhotoFmt::Page,
            page_mm: (210.0, 297.0),
            page_for: None,
            printer_margin_mm: 5.0,
            brightness: 0.0,
            contrast: 0.0,
            saturation: 0.0,
            temperature: 0.0,
            red: 0.0,
            green: 0.0,
            blue: 0.0,
            invert: false,
            color_mode: print::ColorMode::Auto,
            color_chosen: false,
            duplex: print::Duplex::Off,
            tone_applied: None,
            repeat: 1,
            custom_cm: (10.0, 15.0),
            use_defaults: false,
            margin_locked: false,
            saved_prefs: String::new(),
            poster: false,
            poster_cols: 2,
            poster_rows: 2,
            manual_place: false,
            img_offset_mm: (0.0, 0.0),
            img_zoom: 1.0,
            img_turn: 0,
            auto_close: false,
        }
    }
}

/// Azioni richieste dall'interfaccia, eseguite a fine frame.
enum Act {
    Next,
    Prev,
    First,
    Last,
    Goto(usize),
    ActivateTab(usize),
    CloseTab(usize),
    OpenDialog,
    OpenFolder,
    RotateLeft,
    RotateRight,
    Fit,
    Actual,
    ShowPrint(Scope),
    About,
    DefaultApps,
    Fullscreen,
    ToggleCrop,
    SaveCropCopy,
    ShowSettings,
    OpenWith,
    CopyImage,
    Share,
    Quit,
}

/// Invio come azione principale di un dialogo (Stampa, Mantieni, Chiudi...).
/// Vale solo se nessun controllo ha il fuoco e nessun popup/menu è aperto:
/// con un pulsante/campo a fuoco Invio è suo (egui lo attiva o conferma il
/// valore) e non deve far partire anche l'azione principale (doppio invio).
/// Tab/Maiusc+Tab sono già gestiti da egui tra i controlli a fuoco visibile.
fn dialog_enter(ctx: &egui::Context) -> bool {
    if ctx.memory(|m| m.any_popup_open() || m.focused().is_some()) {
        return false;
    }
    consume_fresh_key(ctx, egui::Key::Enter)
}

/// Esc come annulla/chiudi di un dialogo. Se un popup è aperto (es. elenco
/// stampanti) Esc chiude solo quello e il dialogo resta.
fn dialog_escape(ctx: &egui::Context) -> bool {
    if ctx.memory(|m| m.any_popup_open()) {
        return false;
    }
    consume_fresh_key(ctx, egui::Key::Escape)
}

/// Consuma il tasto solo alla prima pressione: tenendolo premuto, le
/// ripetizioni automatiche non devono ripetere l'azione.
fn consume_fresh_key(ctx: &egui::Context, key: egui::Key) -> bool {
    let fresh = ctx.input(|i| {
        i.events.iter().any(|e| {
            matches!(e, egui::Event::Key { key: k, pressed: true, repeat: false, .. } if *k == key)
        })
    });
    ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)) && fresh
}

/// All'apertura di un dialogo toglie il fuoco rimasto sulla finestra dietro:
/// così Invio è l'azione principale e Tab parte dal primo controllo.
fn surrender_focus(ctx: &egui::Context) {
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
}

struct App {
    tabs: Vec<Tab>,
    active: usize,
    loader: loader::Loader,
    full: HashMap<PathBuf, ImgTex>,
    thumbs: HashMap<PathBuf, egui::TextureHandle>,
    bad_thumbs: HashSet<PathBuf>,
    failed: HashMap<PathBuf, String>,
    rotations: HashMap<PathBuf, u8>,
    acts: Vec<Act>,
    show_about: bool,
    /// controllo aggiornamenti in corso (risposta dal thread di rete)
    update_rx: Option<Receiver<UpdateCheck>>,
    /// ultimo esito del controllo aggiornamenti
    update_result: Option<UpdateCheck>,
    show_settings: bool,
    light_theme: bool,
    /// interfaccia in inglese (scelto dalle Impostazioni)
    english: bool,
    /// stampante da proporre all'apertura della stampa: "sistema", "ultima" o il suo nome
    startup_printer: String,
    show_strip: bool,
    print: PrintUi,
    print_pending_start: bool,
    print_pending_save_pdf: bool,
    print_pending_cancel: bool,
    icon_tex: Option<egui::TextureHandle>,
    last_full_req: Vec<PathBuf>,
    last_preview_req: Vec<PathBuf>,
    last_thumb_req: Vec<PathBuf>,
    /// true = l'immagine corrente è ingrandita e serve la versione intera
    want_full: bool,
    /// ritagli per immagine (in orientamento di visualizzazione)
    crops: HashMap<PathBuf, [f32; 4]>,
    crop_mode: bool,
    crop_edit: [f32; 4],
    /// piccole copie delle anteprime (per la stampa con chiaro/scuro in tempo reale)
    small_src: HashMap<PathBuf, egui::ColorImage>,
    /// dialogo "mantenere i ritagli?" alla chiusura
    close_prompt: bool,
    /// all'apertura di un dialogo: togli il fuoco dalla finestra dietro
    dlg_kbd_reset: bool,
    /// all'ingresso nel ritaglio: idem, Invio/Esc sono della barra
    crop_kbd_reset: bool,
    allow_close: bool,
    /// anteprime della stampa già regolate
    print_tex: HashMap<PathBuf, egui::TextureHandle>,
    zoom_text: String,
    meta_cache: (PathBuf, u64),
    last_title: String,
    /// appunti di sistema, tenuti vivi: su Linux il contenuto copiato è ospitato
    /// da chi lo ha messo negli appunti e sparirebbe chiudendoli subito
    clipboard: Option<arboard::Clipboard>,
    /// messaggio breve per l'utente (copia/condivisione), nella barra di stato
    notice: String,
}

// ---------------------------------------------------------------------------
// Avvio
// ---------------------------------------------------------------------------

fn load_window_icon() -> egui::IconData {
    match image::load_from_memory(include_bytes!("../assets/icon.png")) {
        Ok(img) => {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            egui::IconData { rgba: rgba.into_raw(), width: w, height: h }
        }
        Err(_) => egui::IconData::default(),
    }
}

fn main() -> eframe::Result<()> {
    let mut args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    // "--print": arriva dal menu destro di Esplora risorse con più file selezionati
    let print_mode = args.first().map(|a| a.as_os_str() == "--print").unwrap_or(false);
    if print_mode {
        args.remove(0);
        // ogni foto selezionata arriva in un processo a parte: le raccoglie un solo processo
        let file = match args.first() {
            Some(f) => f.clone(),
            None => return Ok(()),
        };
        args = print_queue::submit_and_collect(&file);
        if args.is_empty() {
            return Ok(());
        }
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([780.0, 460.0])
            .with_decorations(false)
            .with_icon(load_window_icon())
            .with_drag_and_drop(true),
        // alla prima apertura la finestra nasce centrata, non dove decide Windows
        centered: true,
        ..Default::default()
    };
    eframe::run_native(APP_NAME, options, Box::new(move |cc| Ok(Box::new(App::new(cc, args, print_mode)))))
}

fn setup_style(ctx: &egui::Context) {
    let light = col::is_light();
    let mut v = if light { egui::Visuals::light() } else { egui::Visuals::dark() };
    v.panel_fill = col::bg();
    v.window_fill = col::panel();
    v.extreme_bg_color = if light { Color32::WHITE } else { Color32::from_rgb(30, 30, 33) };
    v.selection.bg_fill = col::accent().gamma_multiply(0.55);
    if light {
        // tema chiaro: bordi netti e sfondi distinti, testo sempre leggibile
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, Color32::from_gray(200));
        v.widgets.inactive.weak_bg_fill = Color32::from_gray(238);
        v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_gray(186));
        v.widgets.hovered.weak_bg_fill = Color32::from_gray(226);
        v.widgets.active.weak_bg_fill = Color32::from_gray(212);
        v.window_stroke = Stroke::new(1.0_f32, Color32::from_gray(194));
    } else {
        // tema scuro: pannelli separati da un bordo visibile
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, Color32::from_gray(62));
        v.widgets.inactive.weak_bg_fill = Color32::from_gray(58);
        v.widgets.hovered.weak_bg_fill = Color32::from_gray(70);
        v.window_stroke = Stroke::new(1.0_f32, Color32::from_gray(64));
    }
    ctx.set_visuals(v);
    ctx.set_zoom_factor(UI_ZOOM);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(10.0, 5.0);
    });
}

fn uv_full() -> Rect {
    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))
}

/// Filtro delle anteprime di stampa: lineare con mipmap, così restano nitide anche rimpicciolite.
fn print_tex_options() -> egui::TextureOptions {
    egui::TextureOptions {
        magnification: egui::TextureFilter::Linear,
        minification: egui::TextureFilter::Linear,
        wrap_mode: egui::TextureWrapMode::ClampToEdge,
        mipmap_mode: Some(egui::TextureFilter::Linear),
    }
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, args: Vec<PathBuf>, print_mode: bool) -> Self {
        col::set_light(load_light_theme());
        i18n::set_english(load_language());
        setup_style(&cc.egui_ctx);

        let icon_tex = image::load_from_memory(include_bytes!("../assets/icon.png")).ok().map(|img| {
            let rgba = img.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let ci = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            cc.egui_ctx.load_texture("app-icon", ci, egui::TextureOptions::LINEAR)
        });

        let mut print_ui = PrintUi::new();
        load_print_prefs(&mut print_ui);
        let startup_printer = load_startup_printer();
        let mut app = App {
            tabs: Vec::new(),
            active: 0,
            loader: loader::Loader::new(cc.egui_ctx.clone()),
            full: HashMap::new(),
            thumbs: HashMap::new(),
            bad_thumbs: HashSet::new(),
            failed: HashMap::new(),
            rotations: HashMap::new(),
            acts: Vec::new(),
            show_about: false,
            update_rx: None,
            update_result: None,
            show_settings: false,
            light_theme: col::is_light(),
            english: i18n::is_english(),
            startup_printer,
            show_strip: true,
            print: print_ui,
            print_pending_start: false,
            print_pending_save_pdf: false,
            print_pending_cancel: false,
            icon_tex,
            last_full_req: Vec::new(),
            last_preview_req: Vec::new(),
            last_thumb_req: Vec::new(),
            want_full: false,
            crops: HashMap::new(),
            crop_mode: false,
            crop_edit: FULL_CROP,
            small_src: HashMap::new(),
            close_prompt: false,
            dlg_kbd_reset: false,
            crop_kbd_reset: false,
            allow_close: false,
            print_tex: HashMap::new(),
            zoom_text: String::new(),
            meta_cache: (PathBuf::new(), 0),
            clipboard: None,
            notice: String::new(),
            last_title: String::new(),
        };
        // ritagli mantenuti dalla sessione precedente
        let (saved_crops, saved_rot) = load_saved_crops();
        app.crops = saved_crops;
        for (p, r) in saved_rot {
            app.rotations.entry(p).or_insert(r);
        }
        for p in args {
            app.open_any(p);
        }
        // stampa dal menu destro: le foto scelte sono già schede, si apre subito la finestra di stampa
        if print_mode && !app.tabs.is_empty() {
            app.open_print(Scope::Tabs);
        }
        app
    }

    // ----- apertura file -------------------------------------------------

    /// Apre un file (in una nuova scheda) o la prima immagine di una cartella.
    fn open_any(&mut self, path: PathBuf) {
        if path.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&path) {
                let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && util::is_supported(p)).collect();
                files.sort_by(|a, b| {
                    let na = a.file_name().and_then(|s| s.to_str()).unwrap_or("");
                    let nb = b.file_name().and_then(|s| s.to_str()).unwrap_or("");
                    util::natural_cmp(na, nb)
                });
                if let Some(first) = files.into_iter().next() {
                    self.open_file(first);
                }
            }
        } else if path.is_file() {
            self.open_file(path);
        }
    }

    fn open_file(&mut self, path: PathBuf) {
        let (files, index) = util::list_siblings(&path);
        self.tabs.push(Tab { files, index, fit: true, scale: 1.0, pan: Vec2::ZERO });
        self.active = self.tabs.len() - 1;
    }

    fn open_dialog(&mut self) {
        let picked = rfd::FileDialog::new()
            .set_title(i18n::t("Apri immagine"))
            .add_filter(i18n::t("Immagini"), util::EXTENSIONS)
            .add_filter(i18n::t("Tutti i file"), &["*"])
            .pick_files();
        if let Some(files) = picked {
            for f in files.into_iter().take(30) {
                self.open_file(f);
            }
        }
    }

    fn open_folder_dialog(&mut self) {
        if let Some(dir) = rfd::FileDialog::new().set_title(i18n::t("Apri cartella")).pick_folder() {
            self.open_any(dir);
        }
    }

    // ----- navigazione ---------------------------------------------------

    fn goto(&mut self, idx: usize) {
        self.crop_mode = false;
        if let Some(tab) = self.tabs.get_mut(self.active) {
            if idx < tab.files.len() && idx != tab.index {
                tab.index = idx;
                tab.fit = true;
                tab.pan = Vec2::ZERO;
            }
        }
    }

    fn step(&mut self, delta: isize) {
        let (n, i) = match self.tabs.get(self.active) {
            Some(t) => (t.files.len() as isize, t.index as isize),
            None => return,
        };
        if n > 1 {
            let next = (i + delta).rem_euclid(n);
            self.goto(next as usize);
        }
    }

    fn close_tab(&mut self, i: usize) {
        if i < self.tabs.len() {
            self.tabs.remove(i);
            if self.tabs.is_empty() {
                self.active = 0;
            } else if self.active >= self.tabs.len() {
                self.active = self.tabs.len() - 1;
            } else if i < self.active {
                self.active -= 1;
            }
        }
    }

    fn rotate(&mut self, quarter_turns: u8) {
        self.crop_mode = false;
        if let Some(tab) = self.tabs.get_mut(self.active) {
            let path = tab.current().to_path_buf();
            tab.fit = true;
            tab.pan = Vec2::ZERO;
            // il ritaglio ruota insieme alla foto
            if let Some(c) = self.crops.get_mut(&path) {
                for _ in 0..quarter_turns {
                    *c = rot_cw(*c);
                }
            }
            let r = self.rotations.entry(path).or_insert(0);
            *r = (*r + quarter_turns) % 4;
        }
    }

    fn open_print(&mut self, scope: Scope) {
        let (printers, default) = print::list_printers();
        let wanted = match self.startup_printer.as_str() {
            "ultima" => read_settings().get("stampa.ultima_stampante").cloned(),
            "sistema" => default.clone(),
            name => Some(name.to_string()),
        };
        self.print.selected = wanted
            .and_then(|w| printers.iter().position(|p| *p == w))
            .or_else(|| default.and_then(|d| printers.iter().position(|p| *p == d)))
            .unwrap_or(0);
        self.print.printers = printers;
        // il colore del driver si usa solo se l'utente non ha mai scelto il suo
        let sel = self.print.printers.get(self.print.selected).cloned();
        if !self.print.color_chosen {
            if let Some(mode) = print::printer_default_color(sel.as_deref()) {
                self.print.color_mode = mode;
            }
        }
        self.print.scope = scope;
        self.print.message.clear();
        self.print.open = true;
        self.print.kbd_reset = true;
    }

    fn apply_actions(&mut self, ctx: &egui::Context) {
        let acts = std::mem::take(&mut self.acts);
        for a in acts {
            match a {
                Act::Next => self.step(1),
                Act::Prev => self.step(-1),
                Act::First => self.goto(0),
                Act::Last => {
                    let n = self.tabs.get(self.active).map(|t| t.files.len()).unwrap_or(0);
                    if n > 0 {
                        self.goto(n - 1);
                    }
                }
                Act::Goto(i) => self.goto(i),
                Act::ActivateTab(i) => {
                    if i < self.tabs.len() {
                        self.active = i;
                    }
                }
                Act::CloseTab(i) => self.close_tab(i),
                Act::OpenDialog => self.open_dialog(),
                Act::OpenFolder => self.open_folder_dialog(),
                Act::RotateLeft => self.rotate(3),
                Act::RotateRight => self.rotate(1),
                Act::Fit => {
                    if let Some(t) = self.tabs.get_mut(self.active) {
                        t.fit = true;
                        t.pan = Vec2::ZERO;
                    }
                }
                Act::Actual => {
                    if let Some(t) = self.tabs.get_mut(self.active) {
                        t.fit = false;
                        t.scale = 1.0;
                        t.pan = Vec2::ZERO;
                    }
                }
                Act::ShowPrint(scope) => self.open_print(scope),
                Act::About => {
                    self.show_about = true;
                    self.dlg_kbd_reset = true;
                }
                Act::DefaultApps => {
                    #[cfg(windows)]
                    {
                        let _ = std::process::Command::new("explorer.exe").arg("ms-settings:defaultapps").spawn();
                    }
                }
                Act::Fullscreen => {
                    let fs = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fs));
                }
                Act::ToggleCrop => self.toggle_crop(),
                Act::SaveCropCopy => self.save_crop_copy(),
                Act::ShowSettings => {
                    self.show_settings = true;
                    self.dlg_kbd_reset = true;
                }
                Act::OpenWith => self.open_with(),
                Act::CopyImage => self.copy_image(),
                Act::Share => self.share_image(),
                Act::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            }
        }
    }

    // ----- ricezione risultati dal loader ---------------------------------

    fn poll_loader(&mut self, ctx: &egui::Context) {
        while let Ok(d) = self.loader.rx.try_recv() {
            match d.image {
                Ok(ci) => {
                    if d.kind != loader::Kind::Thumb {
                        if self.small_src.len() > 16 {
                            self.small_src.clear();
                        }
                        // copia grande abbastanza per un'anteprima di stampa nitida
                        self.small_src.insert(d.path.clone(), shrink(&ci, 768));
                    }
                    let name = format!("{}#{:?}", d.path.display(), d.kind);
                    let tex = ctx.load_texture(name, ci, egui::TextureOptions::LINEAR);
                    match d.kind {
                        loader::Kind::Thumb => {
                            self.thumbs.insert(d.path, tex);
                        }
                        loader::Kind::Preview | loader::Kind::Full => {
                            let entry = self.full.entry(d.path).or_insert(ImgTex { preview: None, full: None, orig: d.orig });
                            entry.orig = d.orig;
                            if d.kind == loader::Kind::Preview {
                                entry.preview = Some(tex);
                            } else {
                                entry.full = Some(tex);
                            }
                        }
                    }
                }
                Err(msg) => match d.kind {
                    loader::Kind::Thumb => {
                        self.bad_thumbs.insert(d.path);
                    }
                    _ => {
                        self.failed.insert(d.path, msg);
                    }
                },
            }
        }
    }

    /// Libera le texture delle immagini non più vicine a quella corrente.
    fn evict(&mut self) {
        let mut keep: HashSet<PathBuf> = HashSet::new();
        for (ti, tab) in self.tabs.iter().enumerate() {
            keep.insert(tab.current().to_path_buf());
            if ti == self.active && tab.files.len() > 1 {
                let n = tab.files.len();
                keep.insert(tab.files[(tab.index + 1) % n].clone());
                keep.insert(tab.files[(tab.index + n - 1) % n].clone());
            }
        }
        if self.full.len() > keep.len() + 1 {
            self.full.retain(|p, _| keep.contains(p));
        }
        if self.thumbs.len() > 700 {
            self.thumbs.clear();
            self.last_thumb_req.clear();
        }
    }

    /// Chiede al loader le immagini e le miniature che servono adesso.
    /// Le immagini vicine si caricano solo come anteprima leggera; la versione intera
    /// solo per l'immagine corrente e solo se è davvero ingrandita.
    fn request_loads(&mut self) {
        let (mut preview_paths, full_paths, thumb_paths) = match self.tabs.get(self.active) {
            Some(tab) => {
                let n = tab.files.len();
                let i = tab.index;
                let mut idxs: Vec<usize> = vec![i];
                for k in [(i + 1) % n, (i + n - 1) % n, (i + 2) % n] {
                    if !idxs.contains(&k) {
                        idxs.push(k);
                    }
                }
                let preview_paths: Vec<PathBuf> = idxs.iter().map(|&k| tab.files[k].clone()).collect();
                let full_paths: Vec<PathBuf> = if self.want_full { vec![tab.files[i].clone()] } else { Vec::new() };

                let mut order: Vec<usize> = Vec::new();
                for k in 0..40 {
                    if i + k < n {
                        order.push(i + k);
                    }
                }
                for k in 1..4 {
                    if i >= k {
                        order.push(i - k);
                    }
                }
                let thumb_paths: Vec<PathBuf> = order.iter().map(|&k| tab.files[k].clone()).collect();
                (preview_paths, full_paths, thumb_paths)
            }
            None => return,
        };

        // le foto che vanno in stampa si preparano anche se sono in altre schede (per l'anteprima reale)
        if self.print.open {
            for (p, _, _) in self.print_items().into_iter().take(self.print.per_page) {
                if !preview_paths.contains(&p) {
                    preview_paths.push(p);
                }
            }
        }

        let preview_req: Vec<PathBuf> = preview_paths
            .into_iter()
            .filter(|p| {
                let have = self.full.get(p).map(|e| e.preview.is_some() || e.full.is_some()).unwrap_or(false);
                !have && !self.failed.contains_key(p)
            })
            .collect();
        if preview_req != self.last_preview_req {
            self.loader.set_previews(preview_req.clone());
            self.last_preview_req = preview_req;
        }

        let full_req: Vec<PathBuf> = full_paths
            .into_iter()
            .filter(|p| !self.full.get(p).map(|e| e.full.is_some()).unwrap_or(false) && !self.failed.contains_key(p))
            .collect();
        if full_req != self.last_full_req {
            self.loader.set_full(full_req.clone());
            self.last_full_req = full_req;
        }

        let thumb_req: Vec<PathBuf> =
            thumb_paths.into_iter().filter(|p| !self.thumbs.contains_key(p) && !self.bad_thumbs.contains(p)).collect();
        if thumb_req != self.last_thumb_req {
            self.loader.set_thumbs(thumb_req.clone());
            self.last_thumb_req = thumb_req;
        }
    }

    /// Prepara le anteprime di stampa con chiaro/scuro, contrasto, colori e inversione
    /// (rifatte solo quando cambiano).
    fn refresh_print_tex(&mut self, ctx: &egui::Context) {
        let want = PrintLook {
            brightness: self.print.brightness,
            contrast: self.print.contrast,
            saturation: self.print.saturation,
            temperature: self.print.temperature,
            red: self.print.red,
            green: self.print.green,
            blue: self.print.blue,
            invert: self.print.invert,
            color_mode: self.print.color_mode,
        };
        if self.print.tone_applied != Some(want) {
            self.print.tone_applied = Some(want);
            self.print_tex.clear();
        }
        let lut = util::tone_lut(want.brightness, want.contrast);
        let adj = util::ColorAdjust {
            saturation: want.saturation,
            warmth: want.temperature,
            red: want.red,
            green: want.green,
            blue: want.blue,
            invert: want.invert,
        };
        for (path, _, _) in self.first_sheet_items() {
            if self.print_tex.contains_key(&path) {
                continue;
            }
            let Some(src) = self.small_src.get(&path) else { continue };
            // stesso criterio della stampa: "Automatico" va in grigio solo per le foto già in grigio
            let gray = match want.color_mode {
                print::ColorMode::Color => false,
                print::ColorMode::Gray => true,
                print::ColorMode::Auto => color_image_is_gray(src),
            };
            let mut img = src.clone();
            for px in img.pixels.iter_mut() {
                let [r, g, b, a] = px.to_array();
                let (r, g, b) = (lut[r as usize], lut[g as usize], lut[b as usize]);
                *px = if gray {
                    let y = adj.apply_gray(gray_level(r, g, b));
                    egui::Color32::from_rgba_premultiplied(y, y, y, a)
                } else {
                    let [r, g, b] = adj.apply([r, g, b]);
                    egui::Color32::from_rgba_premultiplied(r, g, b, a)
                };
            }
            let tex = ctx.load_texture(format!("print-{}", path.display()), img, print_tex_options());
            self.print_tex.insert(path, tex);
        }
    }

    /// Salva la foto ritagliata (con rotazione) come nuovo file: l'originale resta intatto.
    fn save_crop_copy(&mut self) {
        let Some(path) = self.current_path() else { return };
        let Some(crop) = self.crops.get(&path).copied() else { return };
        let rot = self.rotations.get(&path).copied().unwrap_or(0);
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| i18n::t("immagine").to_string());
        let mut dialog = rfd::FileDialog::new()
            .set_file_name(i18n::fill(i18n::t("{}_ritaglio.jpg"), &[stem]))
            .add_filter("JPEG", &["jpg"])
            .add_filter("PNG", &["png"]);
        if let Some(dir) = path.parent() {
            dialog = dialog.set_directory(dir);
        }
        let Some(dest) = dialog.save_file() else { return };
        let jpg = dest
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"));
        let result = print::load_for_print(&path, rot, Some(crop), u32::MAX).and_then(|img| {
            if jpg {
                img.to_rgb8().save(&dest)
            } else {
                img.save(&dest)
            }
            .map_err(|e| e.to_string())
        });
        if let Err(e) = result {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title(i18n::t("Salvataggio non riuscito"))
                .set_description(e.as_str())
                .show();
        }
    }

    fn close_dialog(&mut self, ctx: &egui::Context) {
        if self.dlg_kbd_reset {
            surrender_focus(ctx);
            self.dlg_kbd_reset = false;
        }
        // Invio = Mantieni (azione sicura: i ritagli restano); mai Scarta di
        // default. Esc o clic fuori = Annulla, si resta nel programma.
        let mut choice: Option<u8> = if dialog_enter(ctx) { Some(0) } else { None };
        let n = self.crops.len();
        let modal = egui::Modal::new(egui::Id::new("close_crops_dialog")).show(ctx, |ui| {
            ui.set_max_width(460.0);
            ui.label(egui::RichText::new(i18n::t("Ritagli")).size(16.0).strong());
            ui.add_space(6.0);
            ui.label(i18n::fill(
                i18n::t("Ci sono {} foto ritagliate, ma il ritaglio non modifica i file originali:\nle immagini NON sono state salvate definitivamente.\n\nVuoi mantenere i ritagli alla prossima apertura?"),
                &[n.to_string()],
            ));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(i18n::t("Mantieni")).clicked() {
                    choice = Some(0);
                }
                if ui.button(i18n::t("Scarta")).clicked() {
                    choice = Some(1);
                }
                if ui.button(i18n::t("Annulla")).clicked() {
                    choice = Some(2);
                }
            });
        });
        if choice.is_none() && modal.should_close() {
            choice = Some(2);
        }
        match choice {
            Some(0) => {
                save_crops(&self.crops, &self.rotations);
                self.allow_close = true;
                self.close_prompt = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(1) => {
                if let Some(f) = crops_file() {
                    let _ = fs::remove_file(f);
                }
                self.allow_close = true;
                self.close_prompt = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(_) => self.close_prompt = false,
            None => {}
        }
    }

    /// Foto del primo foglio: con la ripetizione è la prima foto copiata nelle posizioni del foglio.
    fn first_sheet_items(&self) -> Vec<print::Item> {
        if self.print.poster {
            return self.print_items().into_iter().take(1).collect();
        }
        let rep = self.print.repeat.max(1) as usize;
        let cells = util::cells_per_page(self.print.per_page, rep);
        let items = self.print_items();
        if rep > 1 {
            items.into_iter().take(1).cycle().take(cells).collect()
        } else {
            items.into_iter().take(cells).collect()
        }
    }

    /// Foto della prima pagina di stampa, con rotazione e ritaglio, per l'anteprima reale.
    fn preview_items(&self) -> Vec<PreviewItem> {
        self.first_sheet_items()
            .into_iter()
            .map(|(path, rot, crop)| {
                let (w, h) = match self.full.get(&path) {
                    Some(e) if e.orig.0 > 0 => e.orig,
                    _ => (2, 3),
                };
                let disp = if rot % 2 == 1 { (h, w) } else { (w, h) };
                let tex = self
                    .print_tex
                    .get(&path)
                    .map(|t| t.id())
                    .or_else(|| self.full.get(&path).and_then(|e| e.preview.as_ref().or(e.full.as_ref())).map(|t| t.id()))
                    .or_else(|| self.thumbs.get(&path).map(|t| t.id()));
                PreviewItem { tex, disp, rot, crop }
            })
            .collect()
    }

    // ----- ritaglio ------------------------------------------------------------

    fn current_path(&self) -> Option<PathBuf> {
        self.tabs.get(self.active).map(|t| t.current().to_path_buf())
    }

    fn toggle_crop(&mut self) {
        if self.crop_mode {
            self.crop_mode = false;
            return;
        }
        if let Some(path) = self.current_path() {
            if let Some(tab) = self.tabs.get_mut(self.active) {
                tab.fit = true;
                tab.pan = Vec2::ZERO;
            }
            self.crop_edit = self.crops.get(&path).copied().unwrap_or(FULL_CROP);
            self.crop_mode = true;
            self.crop_kbd_reset = true;
        }
    }

    fn apply_crop(&mut self) {
        if let Some(path) = self.current_path() {
            if is_full(self.crop_edit) {
                self.crops.remove(&path);
            } else {
                self.crops.insert(path, self.crop_edit);
            }
        }
        self.crop_mode = false;
    }

    /// Dimensioni della foto corrente (con rotazione e ritaglio) a 300 dpi, per la finestra di stampa.
    fn current_size_text(&self) -> String {
        let path = match self.current_path() {
            Some(p) => p,
            None => return String::new(),
        };
        let (w, h) = match self.full.get(&path) {
            Some(e) if e.orig.0 > 0 => e.orig,
            _ => return i18n::t("Dimensioni: in caricamento…").to_string(),
        };
        let rot = self.rotations.get(&path).copied().unwrap_or(0);
        let (mut w, mut h) = if rot % 2 == 1 { (h, w) } else { (w, h) };
        if let Some(c) = self.crops.get(&path) {
            w = (((c[2] - c[0]).max(0.0)) * w as f32).round() as u32;
            h = (((c[3] - c[1]).max(0.0)) * h as f32).round() as u32;
        }
        let cm = |px: u32| px as f32 / 300.0 * 2.54;
        i18n::fill(
            i18n::t("Foto corrente: {} × {} px → a 300 dpi: {} × {} cm"),
            &[w.to_string(), h.to_string(), format!("{:.1}", cm(w)), format!("{:.1}", cm(h))],
        )
    }

    /// Riquadro di ritaglio sopra l'immagine. In modifica si trascina (angoli, lati o interno);
    /// fuori dalla modifica mostra solo il risultato in ombra.
    fn crop_overlay(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, painter: &egui::Painter, disp: Rect, path: &Path) {
        if self.crop_kbd_reset {
            surrender_focus(ctx);
            self.crop_kbd_reset = false;
        }
        let editing = self.crop_mode;
        let mut c = if editing { self.crop_edit } else { self.crops.get(path).copied().unwrap_or(FULL_CROP) };
        let pt = |x: f32, y: f32| pos2(disp.left() + x * disp.width(), disp.top() + y * disp.height());
        let r = Rect::from_min_max(pt(c[0], c[1]), pt(c[2], c[3]));

        // parte fuori dal ritaglio in ombra
        let dim = Color32::from_black_alpha(if editing { 150 } else { 110 });
        painter.rect_filled(Rect::from_min_max(disp.min, pos2(disp.right(), r.top())), 0.0, dim);
        painter.rect_filled(Rect::from_min_max(pos2(disp.left(), r.bottom()), disp.max), 0.0, dim);
        painter.rect_filled(Rect::from_min_max(pos2(disp.left(), r.top()), pos2(r.left(), r.bottom())), 0.0, dim);
        painter.rect_filled(Rect::from_min_max(pos2(r.right(), r.top()), pos2(disp.right(), r.bottom())), 0.0, dim);
        painter.rect_stroke(r, 0.0, Stroke::new(1.5_f32, Color32::WHITE), egui::StrokeKind::Outside);
        if !editing {
            return;
        }

        // trascinando l'interno si sposta il riquadro (registrato prima: le maniglie hanno la precedenza)
        let inner = ui.interact(r, ui.id().with("crop_move"), egui::Sense::drag());
        if inner.dragged() {
            let d = inner.drag_delta();
            let (dx, dy) = (d.x / disp.width(), d.y / disp.height());
            let (w, h) = (c[2] - c[0], c[3] - c[1]);
            c[0] = (c[0] + dx).min(1.0 - w).max(0.0);
            c[2] = c[0] + w;
            c[1] = (c[1] + dy).min(1.0 - h).max(0.0);
            c[3] = c[1] + h;
        }

        // maniglie: angoli e lati (posizione, lato sinistro, destro, alto, basso)
        let (mx, my) = ((r.left() + r.right()) / 2.0, (r.top() + r.bottom()) / 2.0);
        let handles = [
            (pos2(r.left(), r.top()), true, false, true, false),
            (pos2(mx, r.top()), false, false, true, false),
            (pos2(r.right(), r.top()), false, true, true, false),
            (pos2(r.right(), my), false, true, false, false),
            (pos2(r.right(), r.bottom()), false, true, false, true),
            (pos2(mx, r.bottom()), false, false, false, true),
            (pos2(r.left(), r.bottom()), true, false, false, true),
            (pos2(r.left(), my), true, false, false, false),
        ];
        for (i, (pos, left, right, top, bottom)) in handles.into_iter().enumerate() {
            let hr = Rect::from_center_size(pos, vec2(20.0, 20.0));
            let resp = ui.interact(hr, ui.id().with(("crop_h", i)), egui::Sense::drag());
            if resp.dragged() {
                let d = resp.drag_delta();
                let (dx, dy) = (d.x / disp.width(), d.y / disp.height());
                if left {
                    c[0] = (c[0] + dx).min(c[2] - MIN_CROP).max(0.0);
                }
                if right {
                    c[2] = (c[2] + dx).max(c[0] + MIN_CROP).min(1.0);
                }
                if top {
                    c[1] = (c[1] + dy).min(c[3] - MIN_CROP).max(0.0);
                }
                if bottom {
                    c[3] = (c[3] + dy).max(c[1] + MIN_CROP).min(1.0);
                }
            }
            painter.rect_filled(Rect::from_center_size(pos, vec2(10.0, 10.0)), 2.0, Color32::WHITE);
        }
        self.crop_edit = c;

        // barra con i comandi
        let (mut apply, mut cancel, mut reset) = (false, false, false);
        egui::Area::new(egui::Id::new("crop_bar"))
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -44.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(i18n::fill(
                            i18n::t("Ritaglio libero: {}% × {}%"),
                            &[format!("{:.0}", (c[2] - c[0]) * 100.0), format!("{:.0}", (c[3] - c[1]) * 100.0)],
                        ));
                        apply = ui.button(i18n::t("Applica (Invio)")).clicked();
                        reset = ui.button(i18n::t("Ripristina")).clicked();
                        cancel = ui.button(i18n::t("Annulla (Esc)")).clicked();
                    });
                });
            });
        if apply {
            self.apply_crop();
        } else if cancel {
            self.crop_mode = false;
        } else if reset {
            self.crops.remove(path);
            self.crop_edit = FULL_CROP;
        }
    }

    // ----- tastiera e trascinamento ----------------------------------------

    fn handle_input(&mut self, ctx: &egui::Context) {
        // file trascinati sulla finestra
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for f in dropped {
            if let Some(p) = f.path {
                self.open_any(p);
            }
        }

        // Con un dialogo aperto (o un menu/popup) i tasti sono suoi: niente
        // navigazione foto, rotazione o scorciatoie sulla finestra dietro.
        if self.close_prompt
            || self.show_about
            || self.show_settings
            || self.print.open
            || ctx.memory(|m| m.any_popup_open())
        {
            return;
        }
        if self.crop_mode {
            // Invio applica ed Esc annulla sempre, come scritto nella barra:
            // consumati qui, così un pulsante con il fuoco non li riceve anche
            // lui; gli altri tasti (frecce, spazio) non cambiano foto.
            if consume_fresh_key(ctx, egui::Key::Enter) {
                self.apply_crop();
            } else if consume_fresh_key(ctx, egui::Key::Escape) {
                self.crop_mode = false;
            }
            return;
        }

        let (open, close_tab, print_all, print, fullscreen_key, copy_key) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::CTRL, egui::Key::O),
                i.consume_key(egui::Modifiers::CTRL, egui::Key::W),
                i.consume_key(egui::Modifiers { ctrl: true, shift: true, ..Default::default() }, egui::Key::P),
                i.consume_key(egui::Modifiers::CTRL, egui::Key::P),
                i.consume_key(egui::Modifiers::NONE, egui::Key::F11),
                i.consume_key(egui::Modifiers::CTRL, egui::Key::C),
            )
        });
        if open {
            self.acts.push(Act::OpenDialog);
        }
        if close_tab && !self.tabs.is_empty() {
            self.acts.push(Act::CloseTab(self.active));
        }
        if print_all && !self.tabs.is_empty() {
            self.acts.push(Act::ShowPrint(Scope::Folder));
        } else if print && !self.tabs.is_empty() {
            self.acts.push(Act::ShowPrint(Scope::Current));
        }
        if fullscreen_key {
            self.acts.push(Act::Fullscreen);
        }
        if copy_key && !self.tabs.is_empty() {
            self.acts.push(Act::CopyImage);
        }

        if self.tabs.is_empty() {
            return;
        }
        // ritaglio: C attiva (Invio/Esc sono gestiti sopra, in crop_mode)
        if ctx.input(|i| i.key_pressed(egui::Key::C)) {
            self.acts.push(Act::ToggleCrop);
        }
        let k = |key: egui::Key| ctx.input(|i| i.key_pressed(key));
        // spazio = foto successiva solo senza pulsante a fuoco: con il fuoco
        // lo spazio attiva quel pulsante (egui), non deve anche avanzare
        if k(egui::Key::ArrowRight) || k(egui::Key::ArrowDown) || k(egui::Key::PageDown) || (k(egui::Key::Space) && ctx.memory(|m| m.focused().is_none())) {
            self.acts.push(Act::Next);
        }
        if k(egui::Key::ArrowLeft) || k(egui::Key::ArrowUp) || k(egui::Key::PageUp) || k(egui::Key::Backspace) {
            self.acts.push(Act::Prev);
        }
        if k(egui::Key::Home) {
            self.acts.push(Act::First);
        }
        if k(egui::Key::End) {
            self.acts.push(Act::Last);
        }
        if k(egui::Key::Num0) {
            self.acts.push(Act::Fit);
        }
        if k(egui::Key::Num1) {
            self.acts.push(Act::Actual);
        }
        if k(egui::Key::R) {
            let shift = ctx.input(|i| i.modifiers.shift);
            self.acts.push(if shift { Act::RotateLeft } else { Act::RotateRight });
        }
        if k(egui::Key::Escape) && ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
            self.acts.push(Act::Fullscreen);
        }
    }

    /// Ridimensionamento dai bordi (la finestra non ha la cornice di sistema).
    fn edge_resize(&self, ctx: &egui::Context) {
        let (fullscreen, maximized) = ctx.input(|i| (i.viewport().fullscreen.unwrap_or(false), i.viewport().maximized.unwrap_or(false)));
        if fullscreen || maximized {
            return;
        }
        let pos = match ctx.input(|i| i.pointer.hover_pos()) {
            Some(p) => p,
            None => return,
        };
        let screen = ctx.screen_rect();
        let m = 5.0;
        let left = pos.x - screen.left() < m;
        let right = screen.right() - pos.x < m;
        let top = pos.y - screen.top() < m;
        let bottom = screen.bottom() - pos.y < m;
        use egui::viewport::ResizeDirection as D;
        let (dir, cursor) = match (left, right, top, bottom) {
            (true, _, true, _) => (D::NorthWest, egui::CursorIcon::ResizeNwSe),
            (_, true, true, _) => (D::NorthEast, egui::CursorIcon::ResizeNeSw),
            (true, _, _, true) => (D::SouthWest, egui::CursorIcon::ResizeNeSw),
            (_, true, _, true) => (D::SouthEast, egui::CursorIcon::ResizeNwSe),
            (true, _, _, _) => (D::West, egui::CursorIcon::ResizeHorizontal),
            (_, true, _, _) => (D::East, egui::CursorIcon::ResizeHorizontal),
            (_, _, true, _) => (D::North, egui::CursorIcon::ResizeVertical),
            (_, _, _, true) => (D::South, egui::CursorIcon::ResizeVertical),
            _ => return,
        };
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
        }
    }

    // ----- barra del titolo --------------------------------------------------

    fn title_bar(&mut self, ctx: &egui::Context) {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let has_tabs = !self.tabs.is_empty();
        let multi = self.tabs.get(self.active).map(|t| t.files.len() > 1).unwrap_or(false);

        egui::TopBottomPanel::top("titlebar")
            .exact_height(TITLE_H)
            .frame(egui::Frame::default().fill(col::bar()))
            .show(ctx, |ui| {
                // zona di trascinamento: tutta la barra (i pulsanti sopra hanno la precedenza)
                let bar = ui.max_rect();
                let drag = ui.interact(bar, ui.id().with("title_drag"), egui::Sense::click_and_drag());
                if drag.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if drag.double_clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                }

                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.add_space(10.0);
                    let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), egui::Sense::hover());
                    if let Some(t) = &self.icon_tex {
                        ui.painter().image(t.id(), r, uv_full(), Color32::WHITE);
                    }
                    ui.add_space(2.0);
                    self.menus(ui);
                    ui.add_space(8.0);

                    let budget = (ui.available_width() - RIGHT_W - 44.0).max(80.0);
                    self.tabs_ui(ui, budget);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        if caption_button(ui, Ico::Close).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        let max_ico = if maximized { Ico::Restore } else { Ico::Max };
                        if caption_button(ui, max_ico).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                        }
                        if caption_button(ui, Ico::Min).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }
                        ui.add_space(12.0);
                        if tool_button(ui, Ico::PrintAll, i18n::t("Stampa tutto (Ctrl+Maiusc+P)"), has_tabs).clicked() && has_tabs {
                            self.acts.push(Act::ShowPrint(Scope::Folder));
                        }
                        if tool_button(ui, Ico::Print, i18n::t("Stampa (Ctrl+P)"), has_tabs).clicked() && has_tabs {
                            self.acts.push(Act::ShowPrint(Scope::Current));
                        }
                        if tool_button(ui, Ico::RotR, i18n::t("Ruota a destra (R)"), has_tabs).clicked() && has_tabs {
                            self.acts.push(Act::RotateRight);
                        }
                        if tool_button(ui, Ico::RotL, i18n::t("Ruota a sinistra (Maiusc+R)"), has_tabs).clicked() && has_tabs {
                            self.acts.push(Act::RotateLeft);
                        }
                        if tool_button(ui, Ico::Crop, i18n::t("Ritaglia (C)"), has_tabs).clicked() && has_tabs {
                            self.acts.push(Act::ToggleCrop);
                        }
                        if tool_button(ui, Ico::Next, i18n::t("Successiva (→)"), multi).clicked() && multi {
                            self.acts.push(Act::Next);
                        }
                        if tool_button(ui, Ico::Prev, i18n::t("Precedente (←)"), multi).clicked() && multi {
                            self.acts.push(Act::Prev);
                        }
                    });
                });
            });
    }

    fn menus(&mut self, ui: &mut egui::Ui) {
        let has_tabs = !self.tabs.is_empty();
        ui.menu_button("File", |ui| {
            if menu_item(ui, i18n::t("Apri immagine…"), "Ctrl+O", true) {
                self.acts.push(Act::OpenDialog);
            }
            if menu_item(ui, i18n::t("Apri cartella…"), "", true) {
                self.acts.push(Act::OpenFolder);
            }
            if menu_item(ui, i18n::t("Apri con… (per modificare)"), "", has_tabs && cfg!(windows)) {
                self.acts.push(Act::OpenWith);
            }
            if menu_item(ui, i18n::t("Chiudi scheda"), "Ctrl+W", has_tabs) {
                self.acts.push(Act::CloseTab(self.active));
            }
            let crop_here = self.current_path().is_some_and(|p| self.crops.contains_key(&p));
            if menu_item(ui, i18n::t("Salva ritaglio come copia…"), "", crop_here) {
                self.acts.push(Act::SaveCropCopy);
            }
            if menu_item(ui, i18n::t("Copia immagine"), "Ctrl+C", has_tabs) {
                self.acts.push(Act::CopyImage);
            }
            if menu_item(ui, i18n::t("Condividi"), "", has_tabs) {
                self.acts.push(Act::Share);
            }
            ui.separator();
            if menu_item(ui, i18n::t("Stampa…"), "Ctrl+P", has_tabs) {
                self.acts.push(Act::ShowPrint(Scope::Current));
            }
            if menu_item(ui, i18n::t("Stampa tutto…"), i18n::t("Ctrl+Maiusc+P"), has_tabs) {
                self.acts.push(Act::ShowPrint(Scope::Folder));
            }
            ui.separator();
            if menu_item(ui, i18n::t("Imposta come programma predefinito…"), "", cfg!(windows)) {
                self.acts.push(Act::DefaultApps);
            }
            if menu_item(ui, i18n::t("Impostazioni…"), "", true) {
                self.acts.push(Act::ShowSettings);
            }
            if menu_item(ui, i18n::t("Info"), "", true) {
                self.acts.push(Act::About);
            }
            ui.separator();
            if menu_item(ui, i18n::t("Esci"), "", true) {
                self.acts.push(Act::Quit);
            }
        });
        ui.menu_button(i18n::t("Vista"), |ui| {
            ui.checkbox(&mut self.show_strip, i18n::t("Anteprime dei file successivi"));
            ui.separator();
            if menu_item(ui, i18n::t("Adatta alla finestra"), "0", has_tabs) {
                self.acts.push(Act::Fit);
            }
            if menu_item(ui, i18n::t("Dimensione reale (100%)"), "1", has_tabs) {
                self.acts.push(Act::Actual);
            }
            if menu_item(ui, i18n::t("Ruota a destra"), "R", has_tabs) {
                self.acts.push(Act::RotateRight);
            }
            if menu_item(ui, i18n::t("Ruota a sinistra"), i18n::t("Maiusc+R"), has_tabs) {
                self.acts.push(Act::RotateLeft);
            }
            if menu_item(ui, i18n::t("Ritaglia…"), "C", has_tabs) {
                self.acts.push(Act::ToggleCrop);
            }
            ui.separator();
            if menu_item(ui, i18n::t("Schermo intero"), "F11", true) {
                self.acts.push(Act::Fullscreen);
            }
        });
    }

    fn tabs_ui(&mut self, ui: &mut egui::Ui, budget: f32) {
        let n = self.tabs.len();
        if n > 0 {
            let gap = 4.0;
            let w = ((budget - gap * (n as f32 - 1.0)) / n as f32).clamp(70.0, 200.0);
            for i in 0..n {
                let active = i == self.active;
                let title = self.tabs[i].title();
                let full_path = self.tabs[i].current().display().to_string();
                let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.0), egui::Sense::click());
                let hovered = resp.hovered();

                let bg = if active {
                    col::tab_active()
                } else if hovered {
                    col::tab_hover()
                } else {
                    Color32::TRANSPARENT
                };
                ui.painter().rect_filled(rect, 7.0, bg);

                // pulsante di chiusura della scheda
                let close_rect = Rect::from_center_size(pos2(rect.right() - 15.0, rect.center().y), vec2(20.0, 20.0));
                let close_resp = ui.interact(close_rect, ui.id().with(("tab_close", i)), egui::Sense::click());
                if close_resp.hovered() {
                    ui.painter().rect_filled(close_rect, 5.0, Color32::from_white_alpha(30));
                }
                draw_icon(ui.painter(), Ico::XSmall, close_rect.center(), if active || hovered { col::text() } else { col::text_dim() });

                // titolo troncato con "…"
                let text_color = if active { col::text() } else { col::text_dim() };
                let mut job = egui::text::LayoutJob::simple_singleline(title, FontId::proportional(13.0), text_color);
                job.wrap = egui::text::TextWrapping::truncate_at_width((w - 44.0).max(10.0));
                let galley = ui.painter().layout_job(job);
                let pos = pos2(rect.left() + 11.0, rect.center().y - galley.size().y / 2.0);
                ui.painter().galley(pos, galley, text_color);

                if close_resp.clicked() || resp.middle_clicked() {
                    self.acts.push(Act::CloseTab(i));
                } else if resp.clicked() {
                    self.acts.push(Act::ActivateTab(i));
                }
                let _ = resp.on_hover_text(full_path);
            }
        }
        if tool_button(ui, Ico::Plus, i18n::t("Apri in una nuova scheda (Ctrl+O)"), true).clicked() {
            self.acts.push(Act::OpenDialog);
        }
    }

    // ----- area centrale -----------------------------------------------------

    fn central(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().frame(egui::Frame::default().fill(col::bg())).show(ctx, |ui| {
            if self.tabs.is_empty() {
                self.welcome(ui);
            } else {
                self.viewer(ui, ctx);
            }
        });
    }

    fn welcome(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        ui.allocate_rect(rect, egui::Sense::hover());
        let c = rect.center();
        if let Some(t) = &self.icon_tex {
            let r = Rect::from_center_size(pos2(c.x, c.y - 90.0), vec2(110.0, 110.0));
            ui.painter().image(t.id(), r, uv_full(), Color32::WHITE);
        }
        ui.painter().text(pos2(c.x, c.y - 10.0), Align2::CENTER_CENTER, APP_NAME, FontId::proportional(26.0), col::text());
        ui.painter().text(
            pos2(c.x, c.y + 24.0),
            Align2::CENTER_CENTER,
            i18n::t("Trascina qui un'immagine oppure premi Ctrl+O"),
            FontId::proportional(15.0),
            col::text_dim(),
        );
        let btn = Rect::from_center_size(pos2(c.x, c.y + 70.0), vec2(190.0, 36.0));
        let resp = ui.interact(btn, ui.id().with("welcome_open"), egui::Sense::click());
        let fill = if resp.hovered() { col::accent() } else { col::accent().gamma_multiply(0.8) };
        ui.painter().rect_filled(btn, 8.0, fill);
        ui.painter().text(btn.center(), Align2::CENTER_CENTER, i18n::t("Apri immagine…"), FontId::proportional(15.0), Color32::WHITE);
        if resp.clicked() {
            self.acts.push(Act::OpenDialog);
        }
    }

    fn viewer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let rect = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(rect, egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let ppp = ctx.pixels_per_point();
        let active = self.active;
        self.want_full = false;
        let path = self.tabs[active].current().to_path_buf();
        let rot = self.rotations.get(&path).copied().unwrap_or(0);
        let n_files = self.tabs[active].files.len();
        let hover = ctx.input(|i| i.pointer.hover_pos()).filter(|p| rect.contains(*p));
        let (scroll, zoom_d) = ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));

        let mut zoom_text = String::new();
        let mut disp_rect: Option<Rect> = None;
        {
            let tab = &mut self.tabs[active];
            match self.full.get(&path) {
                Some(entry) if entry.preview.is_some() || entry.full.is_some() => {
                    let (mut iw, mut ih) = (entry.orig.0.max(1) as f32, entry.orig.1.max(1) as f32);
                    if rot % 2 == 1 {
                        std::mem::swap(&mut iw, &mut ih);
                    }
                    // dimensioni intere (per lo zoom); con un ritaglio applicato la vista mostra solo la parte ritagliata
                    let (full_w, full_h) = (iw, ih);
                    let crop_show = if self.crop_mode { None } else { self.crops.get(&path).copied() };
                    if let Some(c) = crop_show {
                        iw *= (c[2] - c[0]).max(0.001);
                        ih *= (c[3] - c[1]).max(0.001);
                    }
                    let avail_px = rect.size() * ppp;
                    let fit_scale = (avail_px.x / iw).min(avail_px.y / ih).min(1.0).max(0.001);

                    // zoom con la rotella (o pizzico) attorno al puntatore
                    if let Some(hp) = hover {
                        if scroll != 0.0 || zoom_d != 1.0 {
                            let cur = if tab.fit { fit_scale } else { tab.scale };
                            let cur_center = rect.center() + if tab.fit { Vec2::ZERO } else { tab.pan };
                            let new_scale = (cur * zoom_d * (scroll * 0.002).exp()).clamp(0.02, 50.0);
                            zoom_about(tab, rect.center(), hp, cur, cur_center, new_scale);
                        }
                    }
                    // doppio clic: 100% sul punto indicato, oppure di nuovo adatta
                    if resp.double_clicked() {
                        if let Some(hp) = hover {
                            if tab.fit && fit_scale < 0.999 {
                                zoom_about(tab, rect.center(), hp, fit_scale, rect.center(), 1.0);
                            } else {
                                tab.fit = true;
                                tab.pan = Vec2::ZERO;
                            }
                        }
                    }
                    // trascinamento per spostare l'immagine (solo se è più grande della vista)
                    let scale_now = if tab.fit { fit_scale } else { tab.scale };
                    let big = iw * scale_now > avail_px.x + 0.5 || ih * scale_now > avail_px.y + 0.5;
                    if resp.dragged() && big && !self.crop_mode {
                        if tab.fit {
                            tab.scale = fit_scale;
                            tab.fit = false;
                            tab.pan = Vec2::ZERO;
                        }
                        tab.pan += resp.drag_delta();
                    }
                    if resp.hovered() && big {
                        ctx.set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
                    }

                    let scale = if tab.fit { fit_scale } else { tab.scale };
                    let size_pts = vec2(iw, ih) * scale / ppp;
                    if !tab.fit {
                        // non lasciare uscire del tutto l'immagine dalla vista
                        let max_pan = ((size_pts + rect.size()) / 2.0 - vec2(60.0, 60.0)).max(Vec2::ZERO);
                        tab.pan.x = tab.pan.x.clamp(-max_pan.x, max_pan.x);
                        tab.pan.y = tab.pan.y.clamp(-max_pan.y, max_pan.y);
                    }
                    let center = rect.center() + if tab.fit { Vec2::ZERO } else { tab.pan };

                    // anteprima leggera se si vede piccola, versione completa se si ingrandisce
                    let shown_long = full_w.max(full_h) * scale;
                    self.want_full = shown_long > loader::PREVIEW_SIDE as f32 * 0.9;
                    let tex = match (&entry.full, &entry.preview) {
                        (Some(f), Some(p)) => {
                            if shown_long > loader::PREVIEW_SIDE as f32 * 0.9 {
                                Some(f)
                            } else {
                                Some(p)
                            }
                        }
                        (Some(f), None) => Some(f),
                        (None, Some(p)) => Some(p),
                        (None, None) => None,
                    };
                    if let Some(t) = tex {
                        match crop_show {
                            None => paint_image(&painter, t.id(), center, size_pts, rot),
                            Some(c) => {
                                // la foto intera sta dietro e si vede solo la parte ritagliata
                                let full_pts = vec2(full_w, full_h) * scale / ppp;
                                let origin = center - size_pts / 2.0 - vec2(c[0] * full_pts.x, c[1] * full_pts.y);
                                let clipped = painter.with_clip_rect(Rect::from_center_size(center, size_pts));
                                paint_image(&clipped, t.id(), origin + full_pts / 2.0, full_pts, rot);
                            }
                        }
                        disp_rect = Some(Rect::from_center_size(center, size_pts));
                    }
                    zoom_text = format!("{:.0}%", scale * 100.0);
                }
                _ => {
                    let msg = match self.failed.get(&path) {
                        Some(e) => i18n::fill(i18n::t("Impossibile aprire questo file\n{}"), &[e.clone()]),
                        None => i18n::t("Caricamento…").to_string(),
                    };
                    painter.text(rect.center(), Align2::CENTER_CENTER, msg, FontId::proportional(16.0), col::text_dim());
                }
            }
        }
        self.zoom_text = zoom_text;
        if let Some(d) = disp_rect {
            if self.crop_mode {
                self.crop_overlay(ui, ctx, &painter, d, &path);
            }
        }

        // frecce laterali visibili quando il mouse è vicino ai bordi (come nel vecchio visualizzatore)
        if n_files > 1 {
            for dir in [-1i32, 1] {
                let x = if dir < 0 { rect.left() + 36.0 } else { rect.right() - 36.0 };
                let r = Rect::from_center_size(pos2(x, rect.center().y), vec2(52.0, 52.0));
                let near = hover.map(|h| (h.x - x).abs() < 110.0).unwrap_or(false);
                if !near {
                    continue;
                }
                let rsp = ui.interact(r, ui.id().with(("nav", dir)), egui::Sense::click());
                let bg = if rsp.hovered() { Color32::from_black_alpha(190) } else { Color32::from_black_alpha(120) };
                painter.circle_filled(r.center(), 24.0, bg);
                draw_icon(&painter, if dir < 0 { Ico::Prev } else { Ico::Next }, r.center(), Color32::WHITE);
                if rsp.clicked() {
                    self.acts.push(if dir < 0 { Act::Prev } else { Act::Next });
                }
            }
        }
    }

    // ----- barra di stato e striscia di anteprime ------------------------------

    fn status_bar(&mut self, ctx: &egui::Context) {
        let (name, idx, n, path) = match self.tabs.get(self.active) {
            Some(t) => (t.title(), t.index, t.files.len(), t.current().to_path_buf()),
            None => return,
        };
        if self.meta_cache.0 != path {
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            self.meta_cache = (path.clone(), size);
        }
        let dims = match self.full.get(&path) {
            Some(e) if e.orig.0 > 0 => {
                let (w, h) = if self.rotations.get(&path).copied().unwrap_or(0) % 2 == 1 { (e.orig.1, e.orig.0) } else { e.orig };
                format!("{} × {} px   •   ", w, h)
            }
            _ => String::new(),
        };
        let text = i18n::fill(
            i18n::t("{}   •   {}{}   •   {} di {}   •   {}"),
            &[
                name,
                dims,
                util::human_size(self.meta_cache.1),
                (idx + 1).to_string(),
                n.to_string(),
                self.zoom_text.clone(),
            ],
        );
        let text = if self.crops.contains_key(&path) { format!("{}   •   {}", text, i18n::t("ritagliata")) } else { text };
        let text = if self.notice.is_empty() { text } else { format!("{}   •   {}", text, self.notice) };
        egui::TopBottomPanel::bottom("status").exact_height(26.0).frame(egui::Frame::default().fill(col::bar())).show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(12.0);
                ui.label(egui::RichText::new(text).size(12.5).color(col::text_dim()));
            });
        });
    }

    fn filmstrip(&mut self, ctx: &egui::Context) {
        if !self.show_strip || self.tabs.is_empty() {
            return;
        }
        let (n, idx) = {
            let t = &self.tabs[self.active];
            (t.files.len(), t.index)
        };
        egui::TopBottomPanel::bottom("strip").exact_height(STRIP_H).frame(egui::Frame::default().fill(col::bar())).show(ctx, |ui| {
            let rect = ui.max_rect();
            let painter = ui.painter_at(rect);
            let item_w = 104.0;
            let item_h = STRIP_H - 16.0;
            let gap = 8.0;
            let per = (((rect.width() - 16.0) / (item_w + gap)).floor() as usize).max(1);
            // parte dal file precedente, così si vede sempre quello corrente e i successivi
            let mut start = idx.saturating_sub(1);
            if start + per > n {
                start = n.saturating_sub(per);
            }

            // rotella sopra la striscia = file precedente/successivo
            if ui.rect_contains_pointer(rect) {
                let raw = ctx.input(|i| i.raw_scroll_delta.y);
                if raw > 0.0 {
                    self.acts.push(Act::Prev);
                } else if raw < 0.0 {
                    self.acts.push(Act::Next);
                }
            }

            for k in 0..per {
                let i = start + k;
                if i >= n {
                    break;
                }
                let path = self.tabs[self.active].files[i].clone();
                let r = Rect::from_min_size(pos2(rect.left() + 8.0 + k as f32 * (item_w + gap), rect.top() + 8.0), vec2(item_w, item_h));
                let rsp = ui.interact(r, ui.id().with(("thumb", i)), egui::Sense::click());
                let current = i == idx;

                let bg = if current {
                    col::tab_active()
                } else if rsp.hovered() {
                    col::tab_hover()
                } else {
                    col::panel()
                };
                painter.rect_filled(r, 6.0, bg);
                if current {
                    painter.add(Shape::closed_line(
                        vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()],
                        Stroke::new(2.0_f32, col::accent()),
                    ));
                }
                let inner = r.shrink(6.0);
                match self.thumbs.get(&path) {
                    Some(t) => {
                        let ts = t.size_vec2();
                        let s = (inner.width() / ts.x).min(inner.height() / ts.y);
                        let tr = Rect::from_center_size(inner.center(), ts * s);
                        painter.image(t.id(), tr, uv_full(), Color32::WHITE);
                    }
                    None => {
                        painter.text(inner.center(), Align2::CENTER_CENTER, "…", FontId::proportional(18.0), col::text_dim());
                    }
                }
                painter.text(
                    r.left_bottom() + vec2(6.0, -4.0),
                    Align2::LEFT_BOTTOM,
                    format!("{}", i + 1),
                    FontId::proportional(10.5),
                    Color32::from_white_alpha(200),
                );
                if rsp.clicked() {
                    self.acts.push(Act::Goto(i));
                }
                let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
                let _ = rsp.on_hover_text(name);
            }
        });
    }

    // ----- finestre: Info e Stampa ---------------------------------------------

    /// Apre la foto con il programma scelto da Windows (finestra "Apri con"), per modificarla.

    /// Copia l'immagine corrente negli appunti come immagine vera (menu File).
    fn copy_image(&mut self) {
        let Some(path) = self.current_path() else { return };
        let rot = self.rotations.get(&path).copied().unwrap_or(0);
        let crop = self.crops.get(&path).copied();
        self.notice = match share::copy_image(&mut self.clipboard, &path, rot, crop) {
            Ok(()) => i18n::t("Immagine copiata negli appunti.").to_string(),
            Err(e) => i18n::fill(i18n::t("Copia non riuscita: {}"), &[e]),
        };
    }

    /// Condivide il file corrente (menu File): finestra di condivisione del
    /// sistema su Windows e macOS; su Linux copia il file negli appunti.
    fn share_image(&mut self) {
        let Some(path) = self.current_path() else { return };
        self.notice = match share::share_file(&mut self.clipboard, &path) {
            Ok(share::Shared::System) => i18n::t("Finestra di condivisione aperta.").to_string(),
            Ok(share::Shared::FileCopied) => {
                i18n::t("File copiato negli appunti: incollalo dove vuoi condividerlo.").to_string()
            }
            Err(e) => i18n::fill(i18n::t("Condivisione non riuscita: {}"), &[e]),
        };
    }

    fn open_with(&mut self) {
        let Some(path) = self.current_path() else { return };
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("rundll32")
                .arg("shell32.dll,OpenAs_RunDLL")
                .arg(&path)
                .spawn();
        }
        #[cfg(not(windows))]
        {
            let _ = path;
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        if self.dlg_kbd_reset {
            surrender_focus(ctx);
            self.dlg_kbd_reset = false;
        }
        // le scelte valgono subito: Invio chiude confermando, Esc/clic fuori chiude
        let mut close = dialog_enter(ctx);
        let before_language = self.english;
        let before = self.light_theme;
        let before_printer = self.startup_printer.clone();
        // elenco stampanti per scegliere quella da usare all'avvio
        if self.print.printers.is_empty() {
            self.print.printers = print::list_printers().0;
        }
        let printers = self.print.printers.clone();
        let modal = egui::Modal::new(egui::Id::new("settings_dialog")).show(ctx, |ui| {
                ui.set_min_width(380.0);
                ui.label(egui::RichText::new(i18n::t("Impostazioni")).size(16.0).strong());
                ui.add_space(6.0);
                ui.label(egui::RichText::new(i18n::t("Lingua")).strong());
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.english, false, "Italiano");
                    ui.radio_value(&mut self.english, true, "English");
                });
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(4.0);
                ui.label(egui::RichText::new(i18n::t("Tema")).strong());
                ui.radio_value(&mut self.light_theme, false, i18n::t("Scuro (predefinito)"));
                ui.radio_value(&mut self.light_theme, true, i18n::t("Chiaro"));
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(4.0);
                ui.label(egui::RichText::new(i18n::t("Stampante all'avvio")).strong());
                let selected = match self.startup_printer.as_str() {
                    "sistema" => i18n::t("Predefinita di Windows").to_string(),
                    "ultima" => i18n::t("Ultima utilizzata").to_string(),
                    name => name.to_string(),
                };
                egui::ComboBox::from_id_salt("startup_printer")
                    .width(330.0)
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.startup_printer, "sistema".to_string(), i18n::t("Predefinita di Windows"));
                        ui.selectable_value(&mut self.startup_printer, "ultima".to_string(), i18n::t("Ultima utilizzata"));
                        if !printers.is_empty() {
                            ui.separator();
                            for name in printers.iter() {
                                ui.selectable_value(&mut self.startup_printer, name.clone(), name.as_str());
                            }
                        }
                    });
                ui.label(
                    egui::RichText::new(i18n::t("È la stampante proposta quando apri la finestra di stampa."))
                        .color(col::text_dim())
                        .size(12.0),
                );
                ui.add_space(10.0);
                if ui.button(i18n::t("Chiudi")).clicked() {
                    close = true;
                }
            });
        if self.english != before_language {
            i18n::set_english(self.english);
            save_language(self.english);
        }
        if self.light_theme != before {
            col::set_light(self.light_theme);
            setup_style(ctx);
            save_light_theme(self.light_theme);
        }
        if self.startup_printer != before_printer {
            save_startup_printer(&self.startup_printer);
        }
        self.show_settings = !(close || modal.should_close());
    }

    fn about_window(&mut self, ctx: &egui::Context) {
        if !self.show_about {
            return;
        }
        if self.dlg_kbd_reset {
            surrender_focus(ctx);
            self.dlg_kbd_reset = false;
        }
        let mut close = dialog_enter(ctx);
        let icon = self.icon_tex.as_ref().map(|t| t.id());
        let checking = self.update_rx.is_some();
        let status = match &self.update_result {
            Some(UpdateCheck::Current) => Some((
                i18n::fill(i18n::t("Hai già l'ultima versione ({})."), &[VERSION.to_string()]),
                None,
            )),
            Some(UpdateCheck::Newer(v)) => Some((
                i18n::fill(i18n::t("È disponibile la versione {}."), &[v.clone()]),
                Some(()),
            )),
            Some(UpdateCheck::Failed(e)) => Some((
                i18n::fill(i18n::t("Controllo non riuscito: {}"), &[e.clone()]),
                None,
            )),
            None => None,
        };
        let mut start_check = false;
        let modal = egui::Modal::new(egui::Id::new("about_dialog")).show(ctx, |ui| {
                ui.set_min_width(360.0);
                ui.vertical_centered(|ui| {
                    ui.add_space(6.0);
                    if let Some(id) = icon {
                        let (r, _) = ui.allocate_exact_size(vec2(84.0, 84.0), egui::Sense::hover());
                        ui.painter().image(id, r, uv_full(), Color32::WHITE);
                    }
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(APP_NAME).size(20.0).strong());
                    ui.label(egui::RichText::new(i18n::fill(i18n::t("Versione {}"), &[VERSION.to_string()])).color(col::text_dim()));
                    ui.add_space(10.0);
                    ui.label(i18n::t(ABOUT_TEXT));
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(i18n::t("Licenza MIT  •  Scritto in Rust con egui")).color(col::text_dim()).size(12.5));
                    ui.add_space(10.0);
                    ui.label(i18n::t("Se vuoi contribuire al mio lavoro, puoi farlo con una piccola donazione simbolica: un'app così utile e gratuita per sempre non la trovi ovunque. Apprezzo il gesto ;-)"));
                    ui.add_space(4.0);
                    ui.hyperlink_to(egui::RichText::new("Donate via PayPal").strong(), "https://paypal.me/PeppeCP");
                    ui.add_space(6.0);
                    ui.hyperlink_to(i18n::t("Codice sorgente su GitHub"), "https://github.com/gsepp86/VISUAL-IMMAGINI-CP");
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!checking, egui::Button::new(i18n::t("Cerca aggiornamenti"))).clicked() {
                            start_check = true;
                        }
                        if ui.button(i18n::t("Chiudi")).clicked() {
                            close = true;
                        }
                        if checking {
                            ui.spinner();
                            ui.label(i18n::t("Controllo in corso…"));
                        }
                    });
                    if let Some((text, newer)) = &status {
                        ui.label(text.clone());
                        if newer.is_some() {
                            ui.hyperlink_to(egui::RichText::new(i18n::t("Scarica la nuova versione")).strong(), RELEASES_PAGE);
                        }
                    }
                    ui.add_space(6.0);
                });
            });
        if start_check {
            let (tx, rx) = channel();
            let ctx2 = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(check_latest_release());
                ctx2.request_repaint();
            });
            self.update_rx = Some(rx);
            self.update_result = None;
        }
        self.show_about = !(close || modal.should_close());
    }

    fn poll_print(&mut self) {
        let mut finished = false;
        let mut printed = false;
        if let Some(run) = &mut self.print.running {
            while let Ok(msg) = run.rx.try_recv() {
                match msg {
                    print::Msg::Progress { done, total } => {
                        run.done = done;
                        run.total = total;
                    }
                    print::Msg::Done { skipped } => {
                        let mut message = match &run.pdf {
                            Some(path) => {
                                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                                i18n::fill(i18n::t("PDF salvato: {}"), &[name.to_string()])
                            }
                            None => i18n::t("Stampa completata.").to_string(),
                        };
                        if !skipped.is_empty() {
                            // foto illeggibili rimaste fuori: si dice, non si finge un successo pulito
                            message.push(' ');
                            message.push_str(&i18n::fill(
                                i18n::t("Attenzione: {} foto non incluse perché illeggibili: {}"),
                                &[skipped.len().to_string(), skipped.join(", ")],
                            ));
                        }
                        self.print.message = message;
                        // con foto mancanti la finestra resta aperta, così l'avviso si legge
                        printed = run.pdf.is_none() && skipped.is_empty();
                        finished = true;
                    }
                    print::Msg::Cancelled => {
                        self.print.message = i18n::t("Stampa annullata.").to_string();
                        finished = true;
                    }
                    print::Msg::Error(e) => {
                        self.print.message = i18n::fill(i18n::t("Errore: {}"), &[e]);
                        finished = true;
                    }
                }
            }
        }
        if finished {
            self.print.running = None;
            // chiusura automatica solo dopo una stampa riuscita (non per PDF, annullamenti o errori)
            if printed && self.print.auto_close {
                self.print.open = false;
            }
        }
    }

    fn print_items(&self) -> Vec<print::Item> {
        let item = |p: &PathBuf| -> print::Item {
            (p.clone(), self.rotations.get(p).copied().unwrap_or(0), self.crops.get(p).copied())
        };
        let mut items: Vec<print::Item> = Vec::new();
        match self.print.scope {
            Scope::Current => {
                if let Some(t) = self.tabs.get(self.active) {
                    items.push(item(&t.current().to_path_buf()));
                }
            }
            Scope::Folder => {
                if let Some(t) = self.tabs.get(self.active) {
                    for p in &t.files {
                        items.push(item(p));
                    }
                }
            }
            Scope::Tabs => {
                for t in &self.tabs {
                    items.push(item(&t.current().to_path_buf()));
                }
            }
        }
        items
    }

    /// Lavoro di stampa con le scelte correnti (None se non c'è niente da stampare).
    fn make_job(&self) -> Option<(print::Job, usize)> {
        let mut items = self.print_items();
        if items.is_empty() {
            return None;
        }
        // quarti di giro scelti a mano per il formato personalizzato
        let turn = self.print.image_turn();
        if turn != 0 {
            if let Some(it) = items.first_mut() {
                for _ in 0..turn {
                    it.2 = it.2.map(rot_cw);
                }
                it.1 = (it.1 + turn) % 4;
            }
        }
        let copies = self.print.copies.max(1);
        let repeat = self.print.repeat.max(1);
        let poster = self.print.poster.then_some((self.print.poster_cols.max(1), self.print.poster_rows.max(1)));
        let (items, total) = match poster {
            Some((c, r)) => (items.into_iter().take(1).collect::<Vec<_>>(), (c * r) as usize * copies as usize),
            None => {
                let t = util::sheet_pages(&items, self.print.per_page, repeat as usize).len() * copies as usize;
                (items, t)
            }
        };
        let job = print::Job {
            printer: self.print.printers.get(self.print.selected).cloned().unwrap_or_default(),
            items,
            per_page: self.print.per_page,
            repeat,
            poster,
            orientation: self.print.orientation,
            margin_mm: self.print.inner_margin_mm(),
            gap_mm: self.print.gap_mm,
            photo_mm: self.print.photo.mm(self.print.custom_cm),
            tone: (self.print.brightness, self.print.contrast),
            color: (self.print.saturation, self.print.temperature),
            rgb: (self.print.red, self.print.green, self.print.blue),
            invert: self.print.invert,
            copies,
            color_mode: self.print.color_mode,
            duplex: self.print.duplex,
            page_mm: self.print.page_mm,
            image_place: if self.print.manual_place && !self.print.poster && self.print.per_page == 1 && self.print.repeat <= 1 {
                Some((self.print.img_offset_mm.0, self.print.img_offset_mm.1, self.print.img_zoom))
            } else {
                None
            },
            fill_page: self.print.photo == PhotoFmt::Fill && !self.print.poster,
            custom_overflow: self.print.photo == PhotoFmt::Custom && !self.print.poster,
        };
        Some((job, total))
    }

    fn start_print(&mut self, ctx: &egui::Context) {
        let printer = match self.print.printers.get(self.print.selected) {
            Some(p) => p.clone(),
            None => {
                self.print.message = i18n::t("Nessuna stampante disponibile.").to_string();
                return;
            }
        };
        if self.print_items().is_empty() {
            self.print.message = i18n::t("Nessuna immagine da stampare.").to_string();
            return;
        }
        save_last_printer(&printer);
        let Some((mut job, total)) = self.make_job() else { return };
        job.printer = printer;
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel2 = Arc::clone(&cancel);
        let ctx2 = ctx.clone();
        std::thread::spawn(move || print::run(job, cancel2, tx, move || ctx2.request_repaint()));
        self.print.message.clear();
        self.print.running = Some(Running { rx, cancel, done: 0, total, pdf: None });
    }

    /// Crea un PDF con le stesse pagine della stampa (non serve una stampante).
    fn export_pdf(&mut self, ctx: &egui::Context) {
        if self.print_items().is_empty() {
            self.print.message = i18n::t("Nessuna immagine da stampare.").to_string();
            return;
        }
        let Some((job, total)) = self.make_job() else { return };
        let stem = self
            .current_path()
            .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| i18n::t("stampa").to_string());
        let mut dialog = rfd::FileDialog::new()
            .set_title(i18n::t("Salva come PDF"))
            .add_filter("PDF", &["pdf"])
            .set_file_name(format!("{}.pdf", stem));
        if let Some(dir) = self.current_path().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
            dialog = dialog.set_directory(dir);
        }
        let Some(dest) = dialog.save_file() else { return };
        let dest = if dest.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
            dest
        } else {
            dest.with_extension("pdf")
        };
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel2 = Arc::clone(&cancel);
        let ctx2 = ctx.clone();
        let file = dest.clone();
        std::thread::spawn(move || print::run_pdf(job, file, cancel2, tx, move || ctx2.request_repaint()));
        self.print.message.clear();
        self.print.running = Some(Running { rx, cancel, done: 0, total, pdf: Some(dest) });
    }

    fn print_window(&mut self, ctx: &egui::Context) {
        if !self.print.open {
            return;
        }
        let n_folder = self.tabs.get(self.active).map(|t| t.files.len()).unwrap_or(0);
        let n_tabs = self.tabs.len();
        let count = match self.print.scope {
            Scope::Current => n_tabs.min(1),
            Scope::Folder => n_folder,
            Scope::Tabs => n_tabs,
        };
        let cur_info = self.current_size_text();
        let sel_name = self.print.printers.get(self.print.selected).cloned();
        if self.print.page_for != sel_name {
            self.print.page_mm = print::printer_page_mm(sel_name.as_deref());
            self.print.printer_margin_mm = print::printer_min_margin_mm(sel_name.as_deref());
            let first = self.print.page_for.is_none();
            if !(first && self.print.margin_locked) {
                self.print.margin_mm = self.print.printer_margin_mm.min(30.0);
            }
            self.print.margin_locked = false;
            // la scelta dei colori dell'utente vince su quella del driver
            if !self.print.color_chosen {
                if let Some(mode) = print::printer_default_color(sel_name.as_deref()) {
                    self.print.color_mode = mode;
                }
            }
            self.print.page_for = sel_name.clone();
        }
        self.refresh_print_tex(ctx);
        let preview_items = self.preview_items();

        let embedded = ctx.embed_viewports();
        let mut open = true;
        let _ = ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("print_window"),
            egui::ViewportBuilder::default()
                .with_title(i18n::t("Stampa"))
                .with_inner_size([PRINT_W, PRINT_H])
                .with_min_inner_size([PRINT_MIN_W, PRINT_MIN_H]),
            |ctx, class| {
                let is_embedded = class == egui::ViewportClass::Embedded || embedded;
                if is_embedded {
                    let mut o = open;
                    let shown = egui::Window::new(i18n::t("Stampa"))
                        .open(&mut o)
                        .collapsible(false)
                        .resizable(true)
                        .movable(true)
                        .pivot(Align2::CENTER_CENTER)
                        .default_pos(ctx.screen_rect().center())
                        .show(ctx, |ui| {
                            let (s, sv, c, cl) = self.print_contents(ui, ctx, &preview_items, &cur_info, count, n_folder, n_tabs);
                            if s { self.print_pending_start = true; }
                            if sv { self.print_pending_save_pdf = true; }
                            if c { self.print_pending_cancel = true; }
                            if cl { open = false; }
                        });
                    // Tab resta dentro la finestra di stampa, non dietro
                    if let Some(resp) = shown {
                        ctx.memory_mut(|m| m.set_modal_layer(resp.response.layer_id));
                    }
                    open = o;
                } else {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let (s, sv, c, cl) = self.print_contents(ui, ctx, &preview_items, &cur_info, count, n_folder, n_tabs);
                        if s { self.print_pending_start = true; }
                        if sv { self.print_pending_save_pdf = true; }
                        if c { self.print_pending_cancel = true; }
                        if cl { open = false; }
                    });
                    if ctx.input(|i| i.viewport().close_requested()) {
                        open = false;
                    }
                }
            },
        );

        if self.print_pending_cancel {
            self.print_pending_cancel = false;
            if let Some(run) = &self.print.running {
                run.cancel.store(true, Ordering::Relaxed);
            }
        }
        if self.print_pending_start {
            self.print_pending_start = false;
            self.start_print(ctx);
        }
        if self.print_pending_save_pdf {
            self.print_pending_save_pdf = false;
            self.export_pdf(ctx);
        }
        self.print.open = open;
    }

    #[allow(clippy::too_many_arguments)]
    fn print_contents(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context, preview_items: &[PreviewItem], cur_info: &str, count: usize, n_folder: usize, n_tabs: usize) -> (bool, bool, bool, bool) {
        let out = print_contents_ui(ui, &mut self.print, preview_items, cur_info, count, n_folder, n_tabs);
        let key = print_prefs_key(&self.print);
        if key != self.print.saved_prefs {
            save_print_prefs(&self.print);
            self.print.saved_prefs = key;
        }
        out
    }
}

/// Contenuto della finestra di stampa; separato da `App` per poterlo impaginare anche nei test.
#[allow(clippy::too_many_arguments)]
fn print_contents_ui(
    ui: &mut egui::Ui,
    p: &mut PrintUi,
    preview_items: &[PreviewItem],
    cur_info: &str,
    count: usize,
    n_folder: usize,
    n_tabs: usize,
) -> (bool, bool, bool, bool) {
    let mut start = false;
    let mut save_pdf = false;
    let mut cancel = false;
    let mut close = false;
    if p.kbd_reset {
        surrender_focus(ui.ctx());
        p.kbd_reset = false;
    }
    // Invio = Stampa, Esc = Chiudi (o Annulla, se sta stampando); con un
    // campo/pulsante a fuoco Invio è suo, vedi dialog_enter
    let enter = dialog_enter(ui.ctx());
    let esc = dialog_escape(ui.ctx());

    ui.set_min_width(PRINT_MIN_W - 40.0);
    // testi un po' più grandi: riempiono il poco spazio bianco che resta a destra
    ui.style_mut()
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(14.5));
    ui.style_mut()
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(14.5));
    if !cfg!(windows) && PLATFORM_NOTE.load(Ordering::Relaxed) {
        ui.colored_label(Color32::from_rgb(255, 190, 80), i18n::t("La stampa è disponibile solo su Windows."));
    }

    // stampante in alto, sopra le due colonne delle impostazioni
    ui.horizontal(|ui| {
        ui.label(i18n::t("Stampante:"));
        let sel = p.printers.get(p.selected).cloned().unwrap_or_else(|| i18n::t("Nessuna stampante trovata").to_string());
        egui::ComboBox::from_id_salt("printer_combo").width(280.0).selected_text(sel).show_ui(ui, |ui| {
            for (i, name) in p.printers.iter().enumerate() {
                ui.selectable_value(&mut p.selected, i, name.as_str());
            }
        });
    });
    ui.separator();

    ui.horizontal_top(|ui| {
        // le colonne prendono lo spazio che resta accanto all'anteprima: il foglio finisce
        // vicino al bordo destro come dal lato opposto, senza spazio vuoto laterale
        let gap = ui.spacing().item_spacing.x;
        // spazi: fra le due colonne (gap + 8 + gap) e fra le colonne e l'anteprima
        let cols_total = (ui.available_width() - PREVIEW_MAX_W - PRINT_GAPS_W - 2.0 * (gap + 8.0 + gap))
            .max(PRINT_COLS_MIN_W);
        let col1_w = (cols_total * 0.48).round();
        let col2_w = cols_total - col1_w;

        // ---------------- impostazioni e azioni (sinistra) ----------------
        ui.vertical(|ui| {
            ui.set_max_width(cols_total);
            ui.horizontal_top(|ui| {
                // colonna 1: cosa stampare, quante copie, orientamento
                ui.vertical(|ui| {
                    ui.set_max_width(col1_w);
                    ui.spacing_mut().item_spacing.y = 3.0;

                    ui.label(egui::RichText::new(i18n::t("Cosa stampare")).strong());
                    ui.radio_value(&mut p.scope, Scope::Current, i18n::t("Immagine corrente"));
                    ui.radio_value(&mut p.scope, Scope::Folder, i18n::fill(i18n::t("Tutte le immagini della cartella ({})"), &[n_folder.to_string()]));
                    ui.radio_value(&mut p.scope, Scope::Tabs, i18n::fill(i18n::t("Immagini di tutte le schede ({})"), &[n_tabs.to_string()]));

                    ui.label(egui::RichText::new(i18n::t("Immagini per pagina")).strong());
                    ui.add_enabled_ui(p.repeat <= 1 && !p.poster, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for &n in util::PER_PAGE_CHOICES {
                                let label = if n == 1 { "1".to_string() } else { i18n::fill(i18n::t("{} in 1"), &[n.to_string()]) };
                                ui.selectable_value(&mut p.per_page, n, label);
                            }
                        });
                    });
                    ui.horizontal(|ui| {
                        ui.label(i18n::t("Copie:"));
                        if ui.small_button("−").clicked() {
                            p.copies = p.copies.saturating_sub(1).max(1);
                        }
                        ui.add(egui::DragValue::new(&mut p.copies).range(1..=99));
                        if ui.small_button("+").clicked() {
                            p.copies = (p.copies + 1).min(99);
                        }
                        ui.add_space(8.0);
                        ui.label(i18n::t("Ripetizioni:")).on_hover_text(i18n::t("Stessa foto più volte nel foglio"));
                        if ui.small_button("−").clicked() {
                            p.repeat = p.repeat.saturating_sub(1).max(1);
                        }
                        ui.add(egui::DragValue::new(&mut p.repeat).range(1..=16));
                        if ui.small_button("+").clicked() {
                            p.repeat = (p.repeat + 1).min(16);
                        }
                    });
                    ui.checkbox(&mut p.use_defaults, i18n::t("Usa queste impostazioni come predefinite"));
                    ui.label(egui::RichText::new(cur_info.to_string()).color(col::text_dim()).size(13.0));
                    if let Some((w, h)) = p.photo.mm(p.custom_cm) {
                        ui.label(
                            egui::RichText::new(i18n::fill(
                                i18n::t("Ogni foto a {}×{} cm, ridotta in proporzione se il foglio è più piccolo"),
                                &[format!("{:.0}", w / 10.0), format!("{:.0}", h / 10.0)],
                            ))
                                .color(col::text_dim())
                                .size(13.0),
                        );
                    }
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(i18n::t("Orientamento")).strong());
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut p.orientation, print::Orientation::Auto, i18n::t("Automatico"));
                        ui.selectable_value(&mut p.orientation, print::Orientation::Portrait, i18n::t("Verticale"));
                        ui.selectable_value(&mut p.orientation, print::Orientation::Landscape, i18n::t("Orizzontale"));
                    });
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(i18n::t("Fronte-retro")).strong());
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut p.duplex, print::Duplex::Off, i18n::t("No"))
                            .on_hover_text(i18n::t("Stampa solo sul fronte del foglio"));
                        ui.selectable_value(&mut p.duplex, print::Duplex::LongEdge, i18n::t("Orizzontale (lato lungo)"))
                            .on_hover_text(i18n::t("Il retro si legge capovolgendo il foglio sul lato lungo, come un libro"));
                        ui.selectable_value(&mut p.duplex, print::Duplex::ShortEdge, i18n::t("Verticale (lato corto)"))
                            .on_hover_text(i18n::t("Il retro si legge capovolgendo il foglio sul lato corto, come un calendario"));
                    });
                });

                ui.add_space(8.0);

                // colonna 2: impostazioni particolari, chiuse in «Avanzate»
                ui.vertical(|ui| {
                    ui.set_max_width(col2_w);
                    ui.spacing_mut().item_spacing.y = 3.0;
                    egui::CollapsingHeader::new(egui::RichText::new(i18n::t("Avanzate")).strong())
                        .id_salt("print_advanced").default_open(false).show(ui, |ui| {

                    ui.label(egui::RichText::new(i18n::t("Colori di stampa")).strong());
                    let color_before = p.color_mode;
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut p.color_mode, print::ColorMode::Auto, i18n::t("Automatico"));
                        ui.selectable_value(&mut p.color_mode, print::ColorMode::Color, i18n::t("Colori"));
                        ui.selectable_value(&mut p.color_mode, print::ColorMode::Gray, i18n::t("Bianco e nero"));
                    });
                    if p.color_mode != color_before {
                        p.color_chosen = true;
                    }
                    ui.label(
                        egui::RichText::new(i18n::t("B/N: scala di grigi; Automatico solo per foto già in grigio"))
                            .color(col::text_dim())
                            .size(13.0),
                    );
                    ui.add(egui::Slider::new(&mut p.margin_mm, 0.0..=30.0).text(i18n::t("Margine (mm)")));
                    ui.label(
                        egui::RichText::new(i18n::fill(
                            i18n::t("Margine minimo stampante: {} mm"),
                            &[format!("{:.1}", p.printer_margin_mm)],
                        ))
                            .color(col::text_dim())
                            .size(13.0),
                    );
                    ui.add(egui::Slider::new(&mut p.gap_mm, 0.0..=20.0).text(i18n::t("Spazio tra le foto (mm)")));
                    ui.add_space(4.0);

                    ui.label(egui::RichText::new(i18n::t("Dimensione foto")).strong());
                    let photo_before = p.photo;
                    ui.radio_value(&mut p.photo, PhotoFmt::Page, PhotoFmt::Page.label());
                    ui.radio_value(&mut p.photo, PhotoFmt::Fill, PhotoFmt::Fill.label())
                        .on_hover_text(i18n::t("Copre tutto il foglio fino ai margini della stampante, tagliando la parte in eccesso"));
                    ui.horizontal_wrapped(|ui| {
                        ui.radio_value(&mut p.photo, PhotoFmt::Cm10x15, i18n::t("10×15 cm"));
                        ui.radio_value(&mut p.photo, PhotoFmt::Cm13x18, i18n::t("13×18 cm"));
                        ui.radio_value(&mut p.photo, PhotoFmt::Custom, i18n::t("Personalizzato"));
                    });
                    if p.photo == PhotoFmt::Custom {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(i18n::t("Larghezza"));
                            ui.add(egui::DragValue::new(&mut p.custom_cm.0).range(1.0..=60.0).speed(0.1).suffix(" cm"));
                            ui.label(i18n::t("Altezza"));
                            ui.add(egui::DragValue::new(&mut p.custom_cm.1).range(1.0..=60.0).speed(0.1).suffix(" cm"));
                        });
                    }
                    if p.photo != photo_before && (p.photo == PhotoFmt::Page || p.photo == PhotoFmt::Fill) {
                        // misure massime: margine al minimo che la stampante permette
                        p.margin_mm = p.printer_margin_mm.min(30.0);
                    }
                    if p.photo != photo_before && p.photo == PhotoFmt::Fill {
                        p.manual_place = false;
                    }
                    if p.photo != photo_before && p.photo != PhotoFmt::Custom {
                        p.img_turn = 0;
                    }
                    ui.checkbox(&mut p.poster, i18n::t("Poster su più fogli"));
                    if p.poster {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(i18n::t("In orizzontale"));
                            ui.add(egui::DragValue::new(&mut p.poster_cols).range(1..=6));
                            ui.label(i18n::t("In verticale"));
                            ui.add(egui::DragValue::new(&mut p.poster_rows).range(1..=6));
                        });
                        ui.label(
                            egui::RichText::new(i18n::fill(
                                i18n::t("Un'immagine su {} fogli; sovrapponi i bordi di circa {} mm."),
                                &[
                                    (p.poster_cols * p.poster_rows).to_string(),
                                    format!("{:.1}", 2.0 * p.printer_margin_mm),
                                ],
                            ))
                            .color(col::text_dim())
                            .size(13.0),
                        );
                    }
                    ui.add_space(4.0);

                    ui.label(egui::RichText::new(i18n::t("Regolazione foto")).strong());
                    ui.add(egui::Slider::new(&mut p.brightness, -1.0..=1.0).text(i18n::t("Chiaro / scuro")));
                    ui.add(egui::Slider::new(&mut p.contrast, -1.0..=1.0).text(i18n::t("Contrasto")));
                    // i colori si regolano solo quando la stampa non è in bianco e nero
                    let colori = p.color_mode != print::ColorMode::Gray;
                    ui.add_enabled_ui(colori, |ui| {
                        ui.add(egui::Slider::new(&mut p.saturation, -1.0..=1.0).text(i18n::t("Saturazione")));
                        ui.add(egui::Slider::new(&mut p.temperature, -1.0..=1.0).text(i18n::t("Temperatura colore")));
                        // correzione dei singoli canali: scavalca la gestione colori del driver
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new(i18n::t("Rosso")).color(Color32::from_rgb(219, 78, 78)).size(13.0));
                            ui.add(egui::DragValue::new(&mut p.red).range(-1.0..=1.0).speed(0.01).fixed_decimals(2));
                            ui.label(egui::RichText::new(i18n::t("Verde")).color(Color32::from_rgb(78, 168, 96)).size(13.0));
                            ui.add(egui::DragValue::new(&mut p.green).range(-1.0..=1.0).speed(0.01).fixed_decimals(2));
                            ui.label(egui::RichText::new(i18n::t("Blu")).color(Color32::from_rgb(86, 132, 224)).size(13.0));
                            ui.add(egui::DragValue::new(&mut p.blue).range(-1.0..=1.0).speed(0.01).fixed_decimals(2));
                        })
                        .response
                        .on_hover_text(i18n::t("Rosso, verde e blu: correzione dei singoli canali, 0 = com'è"));
                    })
                    .response
                    .on_hover_text(i18n::t("I colori si regolano con stampa a colori o automatica"));
                    ui.horizontal(|ui| {
                        ui.toggle_value(&mut p.invert, i18n::t("Inverti colori"))
                            .on_hover_text(i18n::t("Stampa il negativo: vale anche per il bianco e nero"));
                        if ui.button(i18n::t("Reimposta")).clicked() {
                            p.brightness = 0.0;
                            p.contrast = 0.0;
                            p.saturation = 0.0;
                            p.temperature = 0.0;
                            p.red = 0.0;
                            p.green = 0.0;
                            p.blue = 0.0;
                            p.invert = false;
                        }
                    });
                    ui.add_enabled_ui(!p.poster && p.per_page == 1 && p.repeat <= 1, |ui| {
                        ui.checkbox(&mut p.manual_place, i18n::t("Posizionamento manuale"))
                            .on_hover_text(i18n::t("Centra/adatta ai margini"));
                    });
                    });
                });
            });

            // ---------------- azioni, in basso sotto le impostazioni ----------------
            ui.add_space(6.0);
            ui.separator();
            let sel_for_driver = p.printers.get(p.selected).cloned();
            if ui.button(i18n::t("Preferenze e driver della stampante…")).clicked() {
                if let Some(n) = &sel_for_driver {
                    open_printer_driver(n);
                }
            }
            if let Some(run) = &p.running {
                let frac = if run.total > 0 { run.done as f32 / run.total as f32 } else { 0.0 };
                let label = if run.pdf.is_some() {
                    i18n::t("Esportazione PDF… {} di {}")
                } else {
                    i18n::t("Stampa in corso… {} di {}")
                };
                ui.add(egui::ProgressBar::new(frac).text(i18n::fill(
                    label,
                    &[run.done.to_string(), run.total.to_string()],
                )));
                let cancel_label = if run.pdf.is_some() {
                    i18n::t("Annulla esportazione")
                } else {
                    i18n::t("Annulla stampa")
                };
                if ui.button(cancel_label).clicked() || esc {
                    cancel = true;
                }
            } else {
                if !p.message.is_empty() {
                    ui.label(p.message.clone());
                }
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    let can = cfg!(windows) && !p.printers.is_empty() && count > 0;
                    let print_btn = if can {
                        egui::Button::new(
                            egui::RichText::new(i18n::t("Stampa")).strong().color(Color32::WHITE),
                        )
                        .fill(PRINT_ACCENT)
                        .min_size(vec2(120.0, 26.0))
                    } else {
                        egui::Button::new(i18n::t("Stampa")).min_size(vec2(120.0, 26.0))
                    };
                    if ui.add_enabled(can, print_btn).clicked() || (enter && can) {
                        start = true;
                    }
                    if ui.add_enabled(count > 0, egui::Button::new(i18n::t("Salva in PDF…")).min_size(vec2(130.0, 26.0))).clicked() {
                        save_pdf = true;
                    }
                    if ui.add(egui::Button::new(i18n::t("Chiudi")).min_size(vec2(76.0, 26.0))).clicked() || esc {
                        close = true;
                    }
                });
                ui.checkbox(&mut p.auto_close, i18n::t("Chiudi la finestra a stampa eseguita"));
            }
        });

        ui.add_space(8.0);

        // ---------------- anteprima (destra, per tutta l'altezza) ----------------
        ui.vertical(|ui| {
            ui.set_max_width(PREVIEW_MAX_W);
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.label(egui::RichText::new(i18n::t("Anteprima")).strong().size(17.0));
            let cells = util::cells_per_page(p.per_page, p.repeat as usize);
            let manual = p.manual_place && p.per_page == 1 && p.repeat <= 1;
            if p.poster {
                draw_poster_preview(ui, preview_items, p.page_mm, p.poster_cols, p.poster_rows, p.orientation, PREVIEW_MAX_W, PREVIEW_MAX_H);
            } else {
                draw_page_preview(
                    ui,
                    preview_items,
                    p.page_mm,
                    cells,
                    p.orientation,
                    p.inner_margin_mm(),
                    p.gap_mm,
                    p.photo.mm(p.custom_cm),
                    p.photo == PhotoFmt::Fill,
                    p.photo == PhotoFmt::Custom,
                    manual,
                    p.image_turn(),
                    &mut p.img_offset_mm,
                    &mut p.img_zoom,
                    PREVIEW_MAX_W,
                    if manual { PREVIEW_MANUAL_MAX_H } else { PREVIEW_MAX_H },
                );
            }
            ui.label(egui::RichText::new(i18n::t("Foglio fisso: trascina per spostare, rotella per zoom")).color(col::text_dim()).size(13.0));
            let pages = if p.poster {
                (p.poster_cols * p.poster_rows) as usize
            } else {
                util::sheet_count(count, p.per_page, p.repeat as usize)
            };
            let testo = if p.poster {
                i18n::fill(i18n::t("Poster: {} fogli"), &[pages.to_string()])
            } else if p.duplex != print::Duplex::Off {
                // fronte-retro: due pagine per foglio
                let fogli = (pages + 1) / 2;
                i18n::fill(
                    i18n::t("{} immagini → {} pagine, {} fogli in fronte-retro"),
                    &[count.to_string(), pages.to_string(), fogli.to_string()],
                )
            } else {
                i18n::fill(i18n::t("{} immagini → {} pagine"), &[count.to_string(), pages.to_string()])
            };
            ui.label(egui::RichText::new(testo).color(col::text_dim()).size(13.0));

            let manual_available = !p.poster && p.per_page == 1 && p.repeat <= 1;
            if !manual_available {
                ui.label(
                    egui::RichText::new(i18n::t("Sposta e zoom: disponibile con 1 foto per pagina"))
                        .color(col::text_dim())
                        .size(13.0),
                );
            }
            if p.manual_place && manual_available {
                ui.horizontal(|ui| {
                    ui.label(i18n::t("Zoom"));
                    if ui.small_button("-").clicked() { p.img_zoom = (p.img_zoom - 0.1).max(0.1); }
                    ui.add(egui::DragValue::new(&mut p.img_zoom).range(0.1..=8.0).speed(0.05).suffix("×"));
                    if ui.small_button("+").clicked() { p.img_zoom = (p.img_zoom + 0.1).min(8.0); }
                });
                ui.horizontal(|ui| {
                    if ui.button(i18n::t("Centra")).clicked() {
                        p.img_offset_mm = (0.0, 0.0);
                    }
                    if ui.button(i18n::t("Adatta ai margini")).clicked() {
                        // zoom per far stare l'immagine nell'area stampabile
                        if let Some(it) = preview_items.first() {
                            let (fw, fh) = it.cropped_turn(p.image_turn());
                            let img_w_mm = fw as f32 / util::NATURAL_DPI * 25.4;
                            let img_h_mm = fh as f32 / util::NATURAL_DPI * 25.4;
                            // il foglio nell'orientamento scelto, come stampa e anteprima
                            let (pw_mm, ph_mm) = print::sheet_page_mm(p.page_mm, p.orientation);
                            let printable_w = pw_mm - 2.0 * p.inner_margin_mm();
                            let printable_h = ph_mm - 2.0 * p.inner_margin_mm();
                            if img_w_mm > 0.0 && img_h_mm > 0.0 {
                                p.img_zoom = (printable_w / img_w_mm).min(printable_h / img_h_mm).max(0.1);
                            }
                            p.img_offset_mm = (0.0, 0.0);
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(i18n::t("X"));
                    ui.add(egui::DragValue::new(&mut p.img_offset_mm.0).speed(0.5));
                    ui.label(i18n::t("Y"));
                    ui.add(egui::DragValue::new(&mut p.img_offset_mm.1).speed(0.5));
                    if p.photo == PhotoFmt::Custom {
                        if ui.small_button(i18n::t("Ruota 90°")).clicked() {
                            p.img_turn = (p.img_turn + 1) % 4;
                        }
                    }
                });
            }
            // dimensioni immagine in tempo reale
            if let Some(it) = preview_items.first() {
                let (fw, fh) = it.cropped_turn(p.image_turn());
                let img_w_mm = fw as f32 / util::NATURAL_DPI * 25.4;
                let img_h_mm = fh as f32 / util::NATURAL_DPI * 25.4;
                let (disp_w, disp_h) = if p.manual_place && manual_available {
                    (img_w_mm * p.img_zoom, img_h_mm * p.img_zoom)
                } else {
                    (img_w_mm, img_h_mm)
                };
                ui.label(egui::RichText::new(i18n::fill(
                    i18n::t("Immagine: {} × {} mm ({} × {} px)"),
                    &[format!("{:.1}", disp_w), format!("{:.1}", disp_h), fw.to_string(), fh.to_string()],
                )).color(col::text_dim()).size(13.0));
            }
        });
    });

    (start, save_pdf, cancel, close)
}


// ---------------------------------------------------------------------------
// Ciclo principale
// ---------------------------------------------------------------------------

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // esito del controllo aggiornamenti, quando arriva dal thread di rete
        let got = self.update_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(res) = got {
            self.update_result = Some(res);
            self.update_rx = None;
        }
        // alla chiusura, se ci sono ritagli, si chiede cosa farne
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && !self.crops.is_empty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_prompt = true;
            self.dlg_kbd_reset = true;
        }
        if self.close_prompt {
            self.close_dialog(ctx);
        }
        self.poll_loader(ctx);
        self.poll_print();
        self.handle_input(ctx);

        self.title_bar(ctx);
        self.status_bar(ctx);
        self.filmstrip(ctx);
        self.central(ctx);
        self.about_window(ctx);
        self.settings_window(ctx);
        self.print_window(ctx);
        self.edge_resize(ctx);

        self.apply_actions(ctx);
        self.evict();
        self.request_loads();

        // titolo della finestra = nome del file (utile nella barra delle applicazioni)
        let title = match self.tabs.get(self.active) {
            Some(t) => format!("{} - {}", t.title(), APP_NAME),
            None => APP_NAME.to_string(),
        };
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }
    }
}

// ---------------------------------------------------------------------------
// Disegno
// ---------------------------------------------------------------------------

/// Zoom mantenendo fermo il punto sotto il puntatore.
fn zoom_about(tab: &mut Tab, rect_center: Pos2, anchor: Pos2, cur_scale: f32, cur_center: Pos2, new_scale: f32) {
    let v = anchor - cur_center;
    let ratio = new_scale / cur_scale.max(0.0001);
    let new_center = anchor - v * ratio;
    tab.pan = new_center - rect_center;
    tab.scale = new_scale;
    tab.fit = false;
}

/// Disegna una texture centrata, ruotata di `rot` quarti di giro in senso orario.
/// `size` è la dimensione visibile (già ruotata).
fn paint_image(painter: &egui::Painter, tex: egui::TextureId, center: Pos2, size: Vec2, rot: u8) {
    let (w, h) = if rot % 2 == 1 { (size.y, size.x) } else { (size.x, size.y) };
    let (hw, hh) = (w / 2.0, h / 2.0);
    let corners = [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)];
    let uvs = [pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)];
    let (s, c) = match rot % 4 {
        0 => (0.0f32, 1.0f32),
        1 => (1.0, 0.0),
        2 => (0.0, -1.0),
        _ => (-1.0, 0.0),
    };
    let mut mesh = egui::Mesh::with_texture(tex);
    for k in 0..4 {
        let (x, y) = corners[k];
        let px = x * c - y * s;
        let py = x * s + y * c;
        mesh.vertices.push(egui::epaint::Vertex { pos: center + vec2(px, py), uv: uvs[k], color: Color32::WHITE });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.add(Shape::mesh(mesh));
}

/// Luminanza (scala di grigi) di un colore, come nella stampa.
fn gray_level(r: u8, g: u8, b: u8) -> u8 {
    ((r as u32 * 299 + g as u32 * 587 + b as u32 * 114 + 500) / 1000) as u8
}

/// Vero se l'anteprima è (quasi) già in scala di grigi, per il modo "Automatico".
fn color_image_is_gray(img: &egui::ColorImage) -> bool {
    let total = img.pixels.len();
    if total == 0 {
        return true;
    }
    let step = (total / 40000).max(1);
    let mut checked = 0usize;
    let mut colored = 0usize;
    for (i, px) in img.pixels.iter().enumerate() {
        if i % step != 0 {
            continue;
        }
        checked += 1;
        let [r, g, b, _] = px.to_array();
        if r.max(g).max(b) - r.min(g).min(b) > 18 {
            colored += 1;
        }
    }
    checked == 0 || colored * 100 <= checked
}

/// Copia ridotta (lato lungo max `max` px) per l'anteprima di stampa.
fn shrink(ci: &egui::ColorImage, max: usize) -> egui::ColorImage {
    let [w, h] = ci.size;
    if w == 0 || h == 0 {
        return ci.clone();
    }
    let max = max.max(1);
    if w <= max && h <= max {
        return ci.clone();
    }
    // media dei pixel dell'area: niente scalini, l'anteprima resta nitida
    let s = max as f32 / w.max(h) as f32;
    let nw = ((w as f32 * s).round() as usize).max(1);
    let nh = ((h as f32 * s).round() as usize).max(1);
    let (xr, yr) = (w as f32 / nw as f32, h as f32 / nh as f32);
    let mut px = Vec::with_capacity(nw * nh);
    for y in 0..nh {
        let y0 = (y as f32 * yr) as usize;
        let y1 = (((y + 1) as f32 * yr).ceil() as usize).clamp(y0 + 1, h);
        for x in 0..nw {
            let x0 = (x as f32 * xr) as usize;
            let x1 = (((x + 1) as f32 * xr).ceil() as usize).clamp(x0 + 1, w);
            let (mut r, mut g, mut b, mut a, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
            for yy in y0..y1 {
                for xx in x0..x1 {
                    let p = ci.pixels[yy * w + xx];
                    r += p.r() as u32;
                    g += p.g() as u32;
                    b += p.b() as u32;
                    a += p.a() as u32;
                    n += 1;
                }
            }
            let n = n.max(1);
            px.push(egui::Color32::from_rgba_premultiplied(
                (r / n) as u8,
                (g / n) as u8,
                (b / n) as u8,
                (a / n) as u8,
            ));
        }
    }
    let mut img = egui::ColorImage::new([nw, nh], egui::Color32::TRANSPARENT);
    img.pixels = px;
    img
}

/// Pagina con tutte le versioni pubblicate.
/// Dimensioni della finestra di stampa: il contenuto (anteprima + controlli + pulsanti)
/// deve starci dentro senza scorrimento.
const PRINT_W: f32 = 918.0;
/// (comprende i comandi di regolazione dei colori, dei canali RGB e dell'inversione)
const PRINT_H: f32 = 560.0;
const PRINT_MIN_W: f32 = 912.0;
const PRINT_MIN_H: f32 = 540.0;
/// larghezza minima complessiva delle due colonne delle impostazioni
const PRINT_COLS_MIN_W: f32 = 520.0;
/// spazio riservato fra le due colonne, l'anteprima e i bordi della finestra
const PRINT_GAPS_W: f32 = 10.0;
/// ingombro massimo dell'anteprima nel pannello di destra
const PREVIEW_MAX_W: f32 = 240.0;
const PREVIEW_MAX_H: f32 = 350.0;
/// altezza dell'anteprima con posizionamento manuale (sotto ci sono più comandi)
const PREVIEW_MANUAL_MAX_H: f32 = 300.0;
/// rosso del pulsante Stampa, come nella bozza
const PRINT_ACCENT: Color32 = Color32::from_rgb(0x9E, 0x1F, 0x26);
/// L'avviso "solo su Windows" esiste solo fuori da Windows: il test lo spegne
/// per misurare la stessa impaginazione della build Windows.
static PLATFORM_NOTE: AtomicBool = AtomicBool::new(true);

const RELEASES_PAGE: &str = "https://github.com/gsepp86/VISUAL-IMMAGINI-CP/releases";
/// Ultima versione pubblicata (solo lettura, nessun dato dell'utente viene inviato).
const RELEASES_API: &str = "https://api.github.com/repos/gsepp86/VISUAL-IMMAGINI-CP/releases/latest";

/// Esito del controllo aggiornamenti.
enum UpdateCheck {
    Current,
    Newer(String),
    Failed(String),
}

/// Legge l'ultima release su GitHub e la confronta con la versione in uso (bloccante: va in un thread).
fn check_latest_release() -> UpdateCheck {
    let resp = ureq::get(RELEASES_API)
        .set("User-Agent", "VisualizzatoreImmaginiCP")
        .set("Accept", "application/vnd.github+json")
        .timeout(std::time::Duration::from_secs(10))
        .call();
    let body = match resp {
        Ok(r) => match r.into_string() {
            Ok(b) => b,
            Err(e) => return UpdateCheck::Failed(e.to_string()),
        },
        Err(ureq::Error::Status(404, _)) => return UpdateCheck::Failed(i18n::t("nessuna versione pubblicata").to_string()),
        Err(e) => return UpdateCheck::Failed(e.to_string()),
    };
    match util::json_string_field(&body, "tag_name") {
        Some(tag) if util::is_newer_version(&tag, VERSION) => {
            UpdateCheck::Newer(tag.trim_start_matches(|c| c == 'v' || c == 'V').to_string())
        }
        Some(_) => UpdateCheck::Current,
        None => UpdateCheck::Failed(i18n::t("risposta non valida").to_string()),
    }
}

/// File delle impostazioni (%APPDATA%\VisualizzatoreImmaginiCP\impostazioni.txt).
fn settings_file() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("VisualizzatoreImmaginiCP").join("impostazioni.txt"))
}

/// Legge il file delle impostazioni come coppie chiave=valore.
fn read_settings() -> std::collections::BTreeMap<String, String> {
    settings_file()
        .and_then(|f| fs::read_to_string(f).ok())
        .map(|t| {
            t.lines()
                .filter_map(|l| l.split_once('='))
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                .collect()
        })
        .unwrap_or_default()
}

fn write_settings(map: &std::collections::BTreeMap<String, String>) {
    let Some(file) = settings_file() else { return };
    if let Some(dir) = file.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let text: String = map.iter().map(|(k, v)| format!("{}={}\n", k, v)).collect();
    let _ = fs::write(file, text);
}

fn load_light_theme() -> bool {
    read_settings().get("tema").is_some_and(|v| v == "chiaro")
}

/// Lingua dell'interfaccia: inglese se scelta dalle Impostazioni (italiano di serie).
fn load_language() -> bool {
    read_settings().get("lingua").is_some_and(|v| v == "inglese")
}

fn save_language(english: bool) {
    let mut map = read_settings();
    map.insert("lingua".to_string(), if english { "inglese" } else { "italiano" }.to_string());
    write_settings(&map);
}

fn save_light_theme(light: bool) {
    let mut map = read_settings();
    map.insert("tema".to_string(), if light { "chiaro" } else { "scuro" }.to_string());
    write_settings(&map);
}

/// Stampante da proporre all'avvio: "sistema" (predefinita di Windows), "ultima" o il suo nome.
fn load_startup_printer() -> String {
    read_settings().get("stampa.avvio").cloned().unwrap_or_else(|| "sistema".to_string())
}

fn save_startup_printer(value: &str) {
    let mut map = read_settings();
    map.insert("stampa.avvio".to_string(), value.to_string());
    write_settings(&map);
}

fn save_last_printer(name: &str) {
    let mut map = read_settings();
    if map.get("stampa.ultima_stampante").map(String::as_str) == Some(name) {
        return;
    }
    map.insert("stampa.ultima_stampante".to_string(), name.to_string());
    write_settings(&map);
}

/// Impostazioni di stampa salvabili come predefinite (chiavi "stampa.*").
fn print_prefs(p: &PrintUi) -> Vec<(&'static str, String)> {
    let orient = match p.orientation {
        print::Orientation::Auto => "auto",
        print::Orientation::Portrait => "verticale",
        print::Orientation::Landscape => "orizzontale",
    };
    let formato = match p.photo {
        PhotoFmt::Page => "pagina",
        PhotoFmt::Fill => "riempi",
        PhotoFmt::Cm10x15 => "10x15",
        PhotoFmt::Cm13x18 => "13x18",
        PhotoFmt::Custom => "personalizzato",
    };
    let colori = match p.color_mode {
        print::ColorMode::Auto => "automatico",
        print::ColorMode::Color => "colori",
        print::ColorMode::Gray => "bianconero",
    };
    let fronte_retro = match p.duplex {
        print::Duplex::Off => "no",
        print::Duplex::LongEdge => "orizzontale",
        print::Duplex::ShortEdge => "verticale",
    };
    vec![
        ("stampa.perpagina", p.per_page.to_string()),
        ("stampa.ripeti", p.repeat.to_string()),
        ("stampa.orientamento", orient.to_string()),
        ("stampa.margine", p.margin_mm.to_string()),
        ("stampa.spazio", p.gap_mm.to_string()),
        ("stampa.formato", formato.to_string()),
        ("stampa.personalizzato", format!("{};{}", p.custom_cm.0, p.custom_cm.1)),
        ("stampa.poster", if p.poster { "1" } else { "0" }.to_string()),
        ("stampa.poster_colonne", p.poster_cols.to_string()),
        ("stampa.poster_righe", p.poster_rows.to_string()),
        ("stampa.chiaro", p.brightness.to_string()),
        ("stampa.contrasto", p.contrast.to_string()),
        ("stampa.saturazione", p.saturation.to_string()),
        ("stampa.temperatura", p.temperature.to_string()),
        ("stampa.rosso", p.red.to_string()),
        ("stampa.verde", p.green.to_string()),
        ("stampa.blu", p.blue.to_string()),
        ("stampa.inverti", if p.invert { "1" } else { "0" }.to_string()),
        ("stampa.colori", colori.to_string()),
        ("stampa.fronteretro", fronte_retro.to_string()),
        ("stampa.rotazione", p.img_turn.to_string()),
    ]
}

/// Riassunto delle impostazioni di stampa: serve a scrivere su file solo quando cambiano.
fn print_prefs_key(p: &PrintUi) -> String {
    let mut s = format!("predefinite={}\n", p.use_defaults);
    for (k, v) in print_prefs(p) {
        s.push_str(&format!("{}={}\n", k, v));
    }
    s
}

fn save_print_prefs(p: &PrintUi) {
    let mut map = read_settings();
    map.insert("stampa.predefinite".to_string(), if p.use_defaults { "1" } else { "0" }.to_string());
    if p.use_defaults {
        for (k, v) in print_prefs(p) {
            map.insert(k.to_string(), v);
        }
    }
    write_settings(&map);
}

/// Valore di una chiave del file delle impostazioni.
fn setting<'a>(map: &'a std::collections::BTreeMap<String, String>, k: &str) -> Option<&'a str> {
    map.get(k).map(String::as_str)
}

/// Carica le impostazioni di stampa predefinite, se l'utente le ha attivate.
fn load_print_prefs(p: &mut PrintUi) {
    let map = read_settings();
    if setting(&map, "stampa.predefinite") != Some("1") {
        return;
    }
    let num = |k: &str| setting(&map, k).and_then(|v| v.parse::<f32>().ok());
    p.use_defaults = true;
    if let Some(v) = setting(&map, "stampa.perpagina").and_then(|v| v.parse::<usize>().ok()) {
        if util::PER_PAGE_CHOICES.contains(&v) {
            p.per_page = v;
        }
    }
    if let Some(v) = setting(&map, "stampa.ripeti").and_then(|v| v.parse::<u32>().ok()) {
        p.repeat = v.clamp(1, 16);
    }
    p.orientation = match setting(&map, "stampa.orientamento") {
        Some("verticale") => print::Orientation::Portrait,
        Some("orizzontale") => print::Orientation::Landscape,
        _ => print::Orientation::Auto,
    };
    if let Some(v) = num("stampa.margine") {
        p.margin_mm = v.clamp(0.0, 30.0);
    }
    if let Some(v) = num("stampa.spazio") {
        p.gap_mm = v.clamp(0.0, 20.0);
    }
    p.photo = match setting(&map, "stampa.formato") {
        Some("riempi") => PhotoFmt::Fill,
        Some("10x15") => PhotoFmt::Cm10x15,
        Some("13x18") => PhotoFmt::Cm13x18,
        Some("personalizzato") => PhotoFmt::Custom,
        _ => PhotoFmt::Page,
    };
    if let Some((w, h)) = setting(&map, "stampa.personalizzato").and_then(|v| v.split_once(';')) {
        if let (Ok(w), Ok(h)) = (w.trim().parse::<f32>(), h.trim().parse::<f32>()) {
            p.custom_cm = (w.clamp(1.0, 60.0), h.clamp(1.0, 60.0));
        }
    }
    p.poster = setting(&map, "stampa.poster") == Some("1");
    if let Some(v) = setting(&map, "stampa.poster_colonne").and_then(|v| v.parse::<u32>().ok()) {
        p.poster_cols = v.clamp(1, 6);
    }
    if let Some(v) = setting(&map, "stampa.poster_righe").and_then(|v| v.parse::<u32>().ok()) {
        p.poster_rows = v.clamp(1, 6);
    }
    if let Some(v) = num("stampa.chiaro") {
        p.brightness = v.clamp(-1.0, 1.0);
    }
    if let Some(v) = num("stampa.contrasto") {
        p.contrast = v.clamp(-1.0, 1.0);
    }
    if let Some(v) = num("stampa.saturazione") {
        p.saturation = v.clamp(-1.0, 1.0);
    }
    if let Some(v) = num("stampa.temperatura") {
        p.temperature = v.clamp(-1.0, 1.0);
    }
    if let Some(v) = num("stampa.rosso") {
        p.red = v.clamp(-1.0, 1.0);
    }
    if let Some(v) = num("stampa.verde") {
        p.green = v.clamp(-1.0, 1.0);
    }
    if let Some(v) = num("stampa.blu") {
        p.blue = v.clamp(-1.0, 1.0);
    }
    p.invert = setting(&map, "stampa.inverti") == Some("1");
    p.color_mode = match setting(&map, "stampa.colori") {
        Some("colori") => print::ColorMode::Color,
        Some("bianconero") => print::ColorMode::Gray,
        _ => print::ColorMode::Auto,
    };
    // un colore salvato è una scelta dell'utente: non si sostituisce con quello del driver
    p.color_chosen = setting(&map, "stampa.colori").is_some();
    p.duplex = match setting(&map, "stampa.fronteretro") {
        Some("orizzontale") => print::Duplex::LongEdge,
        Some("verticale") => print::Duplex::ShortEdge,
        _ => print::Duplex::Off,
    };
    if let Some(v) = setting(&map, "stampa.rotazione").and_then(|v| v.parse::<u8>().ok()) {
        p.img_turn = v % 4;
    }
    p.margin_locked = true;
    p.saved_prefs = print_prefs_key(p);
}

/// File dei ritagli mantenuti (%APPDATA%\VisualizzatoreImmaginiCP\ritagli.txt).
fn crops_file() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("VisualizzatoreImmaginiCP").join("ritagli.txt"))
}

/// Salva ritagli e rotazione di ogni foto ritagliata: "rot x0 y0 x1 y1<TAB>percorso".
fn save_crops(crops: &HashMap<PathBuf, [f32; 4]>, rotations: &HashMap<PathBuf, u8>) {
    let Some(file) = crops_file() else { return };
    if let Some(dir) = file.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let text: String = crops
        .iter()
        .map(|(p, c)| {
            let rot = rotations.get(p).copied().unwrap_or(0);
            format!("{} {} {} {} {}\t{}\n", rot, c[0], c[1], c[2], c[3], p.to_string_lossy())
        })
        .collect();
    let _ = fs::write(file, text);
}

fn load_saved_crops() -> (HashMap<PathBuf, [f32; 4]>, Vec<(PathBuf, u8)>) {
    let mut crops = HashMap::new();
    let mut rots = Vec::new();
    let Some(file) = crops_file() else { return (crops, rots) };
    let Ok(text) = fs::read_to_string(file) else { return (crops, rots) };
    for line in text.lines() {
        let Some((nums, path)) = line.split_once('\t') else { continue };
        let v: Vec<f32> = nums.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        if v.len() == 5 {
            let p = PathBuf::from(path);
            crops.insert(p.clone(), [v[1], v[2], v[3], v[4]]);
            rots.push((p, v[0] as u8));
        }
    }
    (crops, rots)
}

/// Apre le preferenze e il driver della stampante (formato carta, qualità, colore…).
fn open_printer_driver(name: &str) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("rundll32")
            .args(["printui.dll,PrintUIEntry", "/e", "/n", name])
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = name;
    }
}

/// Foto di una cella dell'anteprima: texture, dimensione dopo rotazione, rotazione e ritaglio.
struct PreviewItem {
    tex: Option<egui::TextureId>,
    /// dimensione visualizzata (dopo rotazione, prima del ritaglio)
    disp: (u32, u32),
    rot: u8,
    crop: Option<[f32; 4]>,
}

impl PreviewItem {
    /// Dimensione della foto come viene stampata (dopo rotazione e ritaglio).
    fn cropped(&self) -> (u32, u32) {
        let c = self.crop.unwrap_or(FULL_CROP);
        let w = ((self.disp.0 as f32) * (c[2] - c[0])).round().max(1.0) as u32;
        let h = ((self.disp.1 as f32) * (c[3] - c[1])).round().max(1.0) as u32;
        (w, h)
    }

    /// Rotazione e ritaglio da usare per disegnare la foto; `turn` = ruotata di un quarto di giro in più
    /// (scelta dall'orientamento automatico), come fa la stampa.
    /// Dimensione come viene stampata, con `turn` quarti di giro in più (90°, 180°, 270°).
    fn cropped_turn(&self, turn: u8) -> (u32, u32) {
        let (w, h) = self.cropped();
        if turn % 2 == 1 {
            (h, w)
        } else {
            (w, h)
        }
    }

    /// Rotazione e ritaglio per disegnare la foto, con `turn` quarti di giro in più
    /// (orientamento automatico o rotazione scelta per il formato personalizzato).
    fn frame_turn(&self, turn: u8) -> (u8, [f32; 4]) {
        let mut c = self.crop.unwrap_or(FULL_CROP);
        for _ in 0..turn % 4 {
            c = rot_cw(c);
        }
        ((self.rot + turn) % 4, c)
    }

    fn frame(&self, turn: bool) -> (u8, [f32; 4]) {
        self.frame_turn(turn as u8)
    }
}

/// Anteprima reale della prima pagina: stessa geometria della stampa (celle, margini, spazi,
/// orientamento automatico, dimensione foto), con le foto vere ruotate, ritagliate e regolate.
#[allow(clippy::too_many_arguments)]
fn draw_page_preview(
    ui: &mut egui::Ui,
    items: &[PreviewItem],
    page_mm: (f32, f32),
    per_page: usize,
    orientation: print::Orientation,
    margin_mm: f32,
    gap_mm: f32,
    photo: Option<(f32, f32)>,
    fill_page: bool,
    custom_overflow: bool,
    manual: bool,
    turn: u8,
    offset_mm: &mut (f32, f32),
    zoom: &mut f32,
    max_w: f32,
    max_h: f32,
) {
    // il verso scelto ribalta la pagina della stampante, come farà il driver
    let (pw_mm, ph_mm) = print::sheet_page_mm(page_mm, orientation);
    // anteprima compatta, affiancata ai controlli
    let s = (max_w / pw_mm).min(max_h / ph_mm);
    let page = vec2(pw_mm * s, ph_mm * s);
    // foglio centrato nella colonna: lo spazio vuoto ai due lati del foglio resta uguale
    let col_w = ui.available_width().max(page.x);
    let (row, resp) = ui.allocate_exact_size(vec2(col_w, page.y), egui::Sense::click_and_drag());
    let rect = Rect::from_min_size(pos2(row.left() + (col_w - page.x) * 0.5, row.top()), page);
    // foglio fisso: il drag muove l'immagine (solo in modalità manuale)
    if manual && resp.dragged() {
        let d = resp.drag_delta();
        offset_mm.0 += d.x / s;
        offset_mm.1 += d.y / s;
    }
    // zoom con la rotella del mouse sull'anteprima (modalità manuale)
    if manual {
        let scroll = ui.input(|i| i.raw_scroll_delta.y);
        if scroll != 0.0 && resp.hovered() {
            *zoom = (*zoom * (1.0 + scroll * 0.0015)).clamp(0.1, 8.0);
        }
    }
    let painter = ui.painter_at(rect.expand(6.0));
    // ombra del foglio, poi foglio bianco con bordo ben visibile
    painter.rect_filled(rect.translate(vec2(3.0, 3.0)), 2.0, Color32::from_black_alpha(90));
    painter.rect_filled(rect, 2.0, Color32::WHITE);
    painter.rect_stroke(rect, 2.0, Stroke::new(1.5_f32, Color32::from_gray(90)), egui::StrokeKind::Outside);

    if manual && items.len() == 1 {
        if let Some(it) = items.first() {
            let (fw, fh) = it.cropped_turn(turn);
            // dimensione naturale dell'immagine in mm, come nella stampa
            let img_w_mm = fw as f32 / util::NATURAL_DPI * 25.4;
            let img_h_mm = fh as f32 / util::NATURAL_DPI * 25.4;
            let zw = img_w_mm * *zoom;
            let zh = img_h_mm * *zoom;
            // margine + spostamento: l'immagine può uscire dal foglio, l'anteprima
            // (ritagliata sul foglio) mostra solo la parte che verrà stampata
            let x_mm = margin_mm + offset_mm.0;
            let y_mm = margin_mm + offset_mm.1;
            let shown = Rect::from_min_size(
                rect.min + vec2(x_mm * s, y_mm * s),
                vec2(zw * s, zh * s),
            );
            let clip = painter.with_clip_rect(rect);
            match it.tex {
                Some(tex) => {
                    let full_size = vec2(shown.width(), shown.height());
                    let origin = shown.min;
                    let full_rect = Rect::from_min_size(origin, full_size);
                    paint_image(&clip, tex, full_rect.center(), full_size, (it.rot + turn) % 4);
                }
                None => {
                    clip.rect_filled(shown, 0.0, Color32::from_rgb(150, 178, 215));
                }
            }
            // bordo dell'immagine
            clip.rect_stroke(shown, 0.0, Stroke::new(1.0_f32, Color32::from_rgb(56, 160, 255)), egui::StrokeKind::Outside);
        }
        return;
    }

    // geometria in decimi di millimetro, come nella stampa
    let (cw, ch) = ((pw_mm * 10.0).round() as i32, (ph_mm * 10.0).round() as i32);
    let (mg, gp) = ((margin_mm * 10.0).round() as i32, (gap_mm * 10.0).round() as i32);
    let photo_u = photo.map(|(w, h)| (w * 10.0, h * 10.0));
    let dims: Vec<(u32, u32)> = items.iter().map(|it| it.cropped()).collect();
    let landscape = print::sheet_landscape(orientation, cw, ch, per_page, mg, gp, &dims, photo_u);
    let cells = util::page_cells(cw, ch, per_page, landscape, mg, gp);
    let k = s / 10.0; // punti per decimo di millimetro
    for (i, cell) in cells.iter().enumerate() {
        let Some(it) = items.get(i) else { break };
        let (fw, fh) = it.cropped();
        let (turn, r) = if fill_page {
            util::place_photo_fill(*cell, fw, fh)
        } else if custom_overflow {
            util::place_photo_custom(*cell, fw, fh, photo_u)
        } else {
            util::place_photo(*cell, fw, fh, photo_u)
        };
        let shown = Rect::from_min_size(
            rect.min + vec2(r.x as f32 * k, r.y as f32 * k),
            vec2(r.w as f32 * k, r.h as f32 * k),
        );
        match it.tex {
            Some(tex) => {
                let (rot, c) = it.frame(turn);
                let full_size = vec2(shown.width() / (c[2] - c[0]), shown.height() / (c[3] - c[1]));
                let origin = shown.min - vec2(c[0] * full_size.x, c[1] * full_size.y);
                let full_rect = Rect::from_min_size(origin, full_size);
                // l'immagine può uscire dal foglio: si vede solo la parte che verrà stampata
                let clipped = painter.with_clip_rect(shown.intersect(rect));
                paint_image(&clipped, tex, full_rect.center(), full_size, rot);
            }
            None => {
                painter.with_clip_rect(rect).rect_filled(shown, 0.0, Color32::from_rgb(150, 178, 215));
            }
        }
    }
}

/// Anteprima del poster: il primo foglio, con la parte della foto che vi cade.
fn draw_poster_preview(ui: &mut egui::Ui, items: &[PreviewItem], page_mm: (f32, f32), cols: u32, rows: u32, orientation: print::Orientation, max_w: f32, max_h: f32) {
    let (pw_mm, ph_mm) = print::sheet_page_mm(page_mm, orientation);
    let s = (max_w / pw_mm).min(max_h / ph_mm);
    let page = vec2(pw_mm * s, ph_mm * s);
    let col_w = ui.available_width().max(page.x);
    let (row, _resp) = ui.allocate_exact_size(vec2(col_w, page.y), egui::Sense::hover());
    let rect = Rect::from_min_size(pos2(row.left() + (col_w - page.x) * 0.5, row.top()), page);
    let painter = ui.painter_at(rect.expand(6.0));
    painter.rect_filled(rect.translate(vec2(3.0, 3.0)), 2.0, Color32::from_black_alpha(90));
    painter.rect_filled(rect, 2.0, Color32::WHITE);
    painter.rect_stroke(rect, 2.0, Stroke::new(1.5_f32, Color32::from_gray(90)), egui::StrokeKind::Outside);

    // stessa geometria della stampa: il poster è cols x rows fogli, in decimi di millimetro
    let (cw, ch) = ((pw_mm * 10.0).round() as i32, (ph_mm * 10.0).round() as i32);
    let (wt, ht) = (cw * cols.max(1) as i32, ch * rows.max(1) as i32);
    let k = s / 10.0;
    if let Some(it) = items.first() {
        let (fw, fh) = it.cropped();
        let (turn, r) = util::place_photo(util::RectI { x: 0, y: 0, w: wt, h: ht }, fw, fh, None);
        let shown = Rect::from_min_size(rect.min + vec2(r.x as f32 * k, r.y as f32 * k), vec2(r.w as f32 * k, r.h as f32 * k));
        let clipped = painter.with_clip_rect(shown.intersect(rect));
        match it.tex {
            Some(tex) => {
                let (rot, c) = it.frame(turn);
                let full_size = vec2(shown.width() / (c[2] - c[0]), shown.height() / (c[3] - c[1]));
                let origin = shown.min - vec2(c[0] * full_size.x, c[1] * full_size.y);
                let full_rect = Rect::from_min_size(origin, full_size);
                paint_image(&clipped, tex, full_rect.center(), full_size, rot);
            }
            None => {
                clipped.rect_filled(shown, 0.0, Color32::from_rgb(150, 178, 215));
            }
        }
    }
}

/// Ritaglio a schermo intero (nessun ritaglio): [x0, y0, x1, y1] normalizzati 0..1.
const FULL_CROP: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
/// Lato minimo di un ritaglio (2% dell'immagine).
const MIN_CROP: f32 = 0.02;

fn is_full(c: [f32; 4]) -> bool {
    c[0] <= 0.001 && c[1] <= 0.001 && c[2] >= 0.999 && c[3] >= 0.999
}

/// Ruota di un quarto di giro in senso orario un ritaglio normalizzato (come la foto ruotata).
fn rot_cw(c: [f32; 4]) -> [f32; 4] {
    [1.0 - c[3], c[0], 1.0 - c[1], c[2]]
}

/// Formato reale della foto alla stampa.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PhotoFmt {
    Page,
    Fill,
    Cm10x15,
    Cm13x18,
    Custom,
}

impl PhotoFmt {
    /// Dimensione in mm (lato corto, lato lungo); None = adatta alla pagina.
    fn mm(self, custom_cm: (f32, f32)) -> Option<(f32, f32)> {
        match self {
            PhotoFmt::Page => None,
            PhotoFmt::Fill => None,
            PhotoFmt::Cm10x15 => Some((100.0, 150.0)),
            PhotoFmt::Cm13x18 => Some((130.0, 180.0)),
            PhotoFmt::Custom => Some((custom_cm.0 * 10.0, custom_cm.1 * 10.0)),
        }
    }
    fn label(self) -> &'static str {
        match self {
            PhotoFmt::Page => i18n::t("Adatta al foglio (massimo ingrandimento)"),
            PhotoFmt::Fill => i18n::t("Riempi foglio (taglia l'eccesso)"),
            PhotoFmt::Cm10x15 => i18n::t("10×15 cm (in proporzione)"),
            PhotoFmt::Cm13x18 => i18n::t("13×18 cm (in proporzione)"),
            PhotoFmt::Custom => i18n::t("Personalizzato (in proporzione)"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ico {
    Prev,
    Next,
    RotL,
    RotR,
    Print,
    PrintAll,
    Min,
    Max,
    Restore,
    Close,
    XSmall,
    Plus,
    Crop,
}

fn draw_icon(p: &egui::Painter, ico: Ico, c: Pos2, color: Color32) {
    let st = Stroke::new(1.7_f32, color);
    let v = |x: f32, y: f32| pos2(c.x + x, c.y + y);
    match ico {
        Ico::Prev => {
            p.add(Shape::line(vec![v(3.5, -7.0), v(-3.5, 0.0), v(3.5, 7.0)], st));
        }
        Ico::Next => {
            p.add(Shape::line(vec![v(-3.5, -7.0), v(3.5, 0.0), v(-3.5, 7.0)], st));
        }
        Ico::Min => {
            p.add(Shape::line_segment([v(-5.0, 0.0), v(5.0, 0.0)], st));
        }
        Ico::Max => {
            p.add(Shape::closed_line(vec![v(-5.0, -5.0), v(5.0, -5.0), v(5.0, 5.0), v(-5.0, 5.0)], st));
        }
        Ico::Restore => {
            p.add(Shape::line(vec![v(-2.0, -5.0), v(5.0, -5.0), v(5.0, 2.0)], st));
            p.add(Shape::closed_line(vec![v(-5.0, -2.0), v(2.0, -2.0), v(2.0, 5.0), v(-5.0, 5.0)], st));
        }
        Ico::Close | Ico::XSmall => {
            let s = if ico == Ico::Close { 5.0 } else { 3.5 };
            p.add(Shape::line_segment([v(-s, -s), v(s, s)], st));
            p.add(Shape::line_segment([v(-s, s), v(s, -s)], st));
        }
        Ico::Crop => {
            // quattro angoli di ritaglio
            for (sx, sy) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                p.add(Shape::line(vec![v(sx * 3.0, sy * 7.0), v(sx * 7.0, sy * 7.0), v(sx * 7.0, sy * 3.0)], st));
            }
        }
        Ico::Plus => {
            p.add(Shape::line_segment([v(-6.0, 0.0), v(6.0, 0.0)], st));
            p.add(Shape::line_segment([v(0.0, -6.0), v(0.0, 6.0)], st));
        }
        Ico::RotL | Ico::RotR => {
            let m = if ico == Ico::RotL { -1.0f32 } else { 1.0 };
            let (a0, a1) = ((-50.0f32).to_radians(), 220.0f32.to_radians());
            let r = 6.5f32;
            let pts: Vec<Pos2> = (0..=16)
                .map(|k| {
                    let a = a0 + (a1 - a0) * (k as f32) / 16.0;
                    pos2(c.x + m * r * a.cos(), c.y + r * a.sin())
                })
                .collect();
            p.add(Shape::line(pts, st));
            let end = pos2(c.x + m * r * a1.cos(), c.y + r * a1.sin());
            let t = vec2(m * (-a1.sin()), a1.cos());
            let n = vec2(m * a1.cos(), a1.sin());
            p.add(Shape::convex_polygon(vec![end + t * 5.0, end + n * 3.8, end - n * 3.8], color, Stroke::NONE));
        }
        Ico::Print | Ico::PrintAll => {
            p.add(Shape::closed_line(vec![v(-4.0, -7.0), v(4.0, -7.0), v(4.0, -2.0), v(-4.0, -2.0)], st));
            p.add(Shape::closed_line(vec![v(-7.5, -2.0), v(7.5, -2.0), v(7.5, 4.5), v(-7.5, 4.5)], st));
            p.add(Shape::closed_line(vec![v(-4.0, 1.5), v(4.0, 1.5), v(4.0, 7.5), v(-4.0, 7.5)], st));
            if ico == Ico::PrintAll {
                p.circle_filled(v(7.5, -6.5), 3.8, col::accent());
            }
        }
    }
}

/// Pulsante della barra del titolo (minimizza / ingrandisci / chiudi), a tutta altezza.
fn caption_button(ui: &mut egui::Ui, ico: Ico) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(46.0, TITLE_H), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let hover = resp.hovered();
        let (bg, fg) = if ico == Ico::Close && hover {
            (col::close_red(), Color32::WHITE)
        } else if hover {
            (Color32::from_white_alpha(22), col::text())
        } else {
            (Color32::TRANSPARENT, col::text())
        };
        ui.painter().rect_filled(rect, 0.0, bg);
        draw_icon(ui.painter(), ico, rect.center(), fg);
        if resp.has_focus() {
            ui.painter().rect_stroke(rect.shrink(1.0), 4.0, Stroke::new(1.5_f32, col::accent()), egui::StrokeKind::Inside);
        }
        draw_icon(ui.painter(), ico, rect.center(), fg);
    }
    resp
}

/// Pulsante strumento con icona disegnata e suggerimento.
fn tool_button(ui: &mut egui::Ui, ico: Ico, tip: &str, enabled: bool) -> egui::Response {
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 30.0), sense);
    if ui.is_rect_visible(rect) {
        if resp.hovered() && enabled {
            ui.painter().rect_filled(rect.shrink(1.0), 6.0, Color32::from_white_alpha(24));
        }
        if resp.has_focus() {
            ui.painter().rect_stroke(rect.shrink(1.0), 6.0, Stroke::new(1.5_f32, col::accent()), egui::StrokeKind::Inside);
        }
        let color = if enabled { col::text() } else { Color32::from_gray(90) };
        draw_icon(ui.painter(), ico, rect.center(), color);
    }
    resp.on_hover_text(tip)
}

fn menu_item(ui: &mut egui::Ui, text: &str, shortcut: &str, enabled: bool) -> bool {
    let mut b = egui::Button::new(text);
    if !shortcut.is_empty() {
        b = b.shortcut_text(shortcut);
    }
    let r = ui.add_enabled(enabled, b);
    if r.clicked() {
        ui.close_menu();
        true
    } else {
        false
    }
}

#[cfg(test)]
mod layout_probe {
    use super::*;

    /// Impagina la finestra di stampa senza backend grafico e restituisce lo spazio occupato.
    fn measure(screen: egui::Vec2, manual: bool) -> egui::Vec2 {
        let ctx = egui::Context::default();
        PLATFORM_NOTE.store(false, Ordering::Relaxed);
        let mut p = PrintUi::new();
        p.printers = vec!["Stampante di prova".to_string()];
        p.manual_place = manual;
        p.per_page = 1;
        p.repeat = 1;
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen));
        let mut used = egui::Vec2::ZERO;
        for _ in 0..3 {
            input.time = Some(1.0);
            let _ = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let out = egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                        print_contents_ui(ui, &mut p, &[], "Foto corrente: 848 × 1200 px", 1, 16, 1)
                    });
                    used = out.content_size;
                });
            });
        }
        PLATFORM_NOTE.store(true, Ordering::Relaxed);
        used
    }

    /// Stampa, Salva in PDF, Chiudi, Posizionamento manuale e misure devono restare
    /// dentro la finestra alla dimensione iniziale e a quella minima.
    /// Invio/Esc di dialogo: liberi valgono, con fuoco o popup no (niente
    /// doppio invio), e la ripetizione automatica non ripete l'azione.
    #[test]
    fn dialog_keys_guards() {
        fn frame(ctx: &egui::Context, key: egui::Key, repeat: bool) -> (bool, bool) {
            let mut input = egui::RawInput::default();
            input.screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)));
            input.events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat,
                modifiers: egui::Modifiers::NONE,
            });
            let mut out = (false, false);
            let _ = ctx.run(input, |ctx| {
                out = (dialog_enter(ctx), dialog_escape(ctx));
            });
            out
        }
        let ctx = egui::Context::default();
        assert_eq!(frame(&ctx, egui::Key::Enter, false), (true, false));
        assert_eq!(frame(&ctx, egui::Key::Escape, false), (false, true));
        assert_eq!(frame(&ctx, egui::Key::Enter, true), (false, false), "repeat");
        // un controllo con il fuoco: Invio è suo, non del dialogo
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("prova")));
        assert_eq!(frame(&ctx, egui::Key::Enter, false), (false, false), "fuoco");
        surrender_focus(&ctx);
        // popup aperto: Esc chiude solo il popup
        ctx.memory_mut(|m| m.open_popup(egui::Id::new("popup")));
        assert_eq!(frame(&ctx, egui::Key::Escape, false), (false, false), "popup");
        assert_eq!(frame(&ctx, egui::Key::Enter, false), (false, false), "popup invio");
    }

    #[test]
    fn print_window_fits() {
        for manual in [false, true] {
            for (w, h) in [(PRINT_W, PRINT_H), (PRINT_MIN_W, PRINT_MIN_H)] {
                let used = measure(egui::vec2(w, h), manual);
                println!("manual={manual} finestra={w}×{h} occupato={used:?}");
                assert!(used.y <= h - 16.0, "contenuto più alto della finestra {w}×{h}: {used:?}");
                assert!(used.x <= w - 16.0, "contenuto più largo della finestra {w}×{h}: {used:?}");
            }
        }
    }
}

//! Stampa: composizione delle pagine N-in-1 e invio alla stampante (solo Windows).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

use image::imageops::{self, FilterType};
use image::{DynamicImage, Rgb, RgbImage, RgbaImage};

use crate::loader;
use crate::util;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Orientation {
    Auto,
    Portrait,
    Landscape,
}

/// Colori della stampa: "Automatico" manda in bianco e nero le foto già in scala di grigi.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColorMode {
    Auto,
    Color,
    Gray,
}

/// Fronte-retro: spento (solo fronte), rilegato sul lato lungo (orizzontale, come un libro)
/// o sul lato corto (verticale, come un calendario). Lo esegue il driver della stampante,
/// che lo dichiara nella DEVMODE con `dmDuplex`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Duplex {
    Off,
    LongEdge,
    ShortEdge,
}

/// (file, rotazione in quarti di giro orari, ritaglio normalizzato [x0, y0, x1, y1] se presente)
pub type Item = (PathBuf, u8, Option<[f32; 4]>);

pub struct Job {
    pub printer: String,
    pub items: Vec<Item>,
    pub per_page: usize,
    /// copie della stessa foto nello stesso foglio (1 = nessuna ripetizione)
    pub repeat: u32,
    /// poster: (fogli in orizzontale, fogli in verticale); la foto è distribuita su tutti i fogli
    pub poster: Option<(u32, u32)>,
    pub orientation: Orientation,
    pub margin_mm: f32,
    pub gap_mm: f32,
    /// formato reale della foto in mm (lato corto, lato lungo); None = adatta alla pagina
    pub photo_mm: Option<(f32, f32)>,
    /// (chiaro/scuro, contrasto), entrambi -1..1
    pub tone: (f32, f32),
    /// (saturazione, temperatura colore), entrambi -1..1: contano solo con stampa a colori o automatica
    pub color: (f32, f32),
    /// inverte i colori (negativo), vale anche per il bianco e nero
    pub invert: bool,
    /// correzione dei singoli canali (rosso, verde, blu), -1..1: solo con stampa a colori o automatica
    pub rgb: (f32, f32, f32),
    /// numero di copie di ogni foglio (minimo 1)
    pub copies: u32,
    /// colori, bianco e nero (scala di grigi) o automatico
    pub color_mode: ColorMode,
    /// fronte-retro: spento, lato lungo (orizzontale) o lato corto (verticale)
    pub duplex: Duplex,
    /// formato del foglio in mm (larghezza, altezza): usato per creare il PDF
    pub page_mm: (f32, f32),
    /// posizionamento manuale dell'immagine: Some((offset_x_mm, offset_y_mm, zoom)) per una sola foto per pagina; None = automatico
    pub image_place: Option<(f32, f32, f32)>,
    /// riempi foglio: l'immagine copre tutta l'area stampabile tagliando l'eccesso
    pub fill_page: bool,
    /// formato personalizzato: la misura scelta vale anche oltre il foglio (tagliata)
    pub custom_overflow: bool,
}

pub enum Msg {
    Progress { done: usize, total: usize },
    /// Finito. `skipped` sono i nomi delle foto illeggibili rimaste fuori (celle bianche):
    /// vanno detti all'utente, non nascosti dietro un "completata".
    Done { skipped: Vec<String> },
    Cancelled,
    Error(String),
}

#[cfg(windows)]
pub fn list_printers() -> (Vec<String>, Option<String>) {
    crate::winprint::list_printers()
}

#[cfg(not(windows))]
pub fn list_printers() -> (Vec<String>, Option<String>) {
    (Vec::new(), None)
}

/// Foglio orizzontale o verticale. Con "Automatico" sceglie il verso che fa stare più foto a dimensione migliore.
#[allow(clippy::too_many_arguments)]
pub fn sheet_landscape(
    orientation: Orientation,
    cw: i32,
    ch: i32,
    per_page: usize,
    margin: i32,
    gap: i32,
    dims: &[(u32, u32)],
    photo: Option<(f32, f32)>,
) -> bool {
    match orientation {
        Orientation::Portrait => false,
        Orientation::Landscape => true,
        Orientation::Auto => util::auto_landscape(cw, ch, per_page, margin, gap, dims, photo),
    }
}

/// Foglio (larghezza, altezza) in mm nell'orientamento scelto: è la pagina che esce dal PDF
/// e la stessa che mostra l'anteprima.
pub fn sheet_page_mm(page_mm: (f32, f32), orientation: Orientation) -> (f32, f32) {
    match orientation {
        Orientation::Portrait if page_mm.0 > page_mm.1 => (page_mm.1, page_mm.0),
        Orientation::Landscape if page_mm.0 < page_mm.1 => (page_mm.1, page_mm.0),
        _ => page_mm,
    }
}

/// Area stampabile della stampante in mm (A4 se non disponibile).
#[cfg(windows)]
pub fn printer_page_mm(name: Option<&str>) -> (f32, f32) {
    name.and_then(|n| crate::winprint::PrinterDc::open(n).ok())
        .map(|dc| dc.printable_mm())
        .unwrap_or((210.0, 297.0))
}

#[cfg(not(windows))]
pub fn printer_page_mm(_name: Option<&str>) -> (f32, f32) {
    (210.0, 297.0)
}

/// Margine minimo della stampante in mm (5 mm se non disponibile).
#[cfg(windows)]
pub fn printer_min_margin_mm(name: Option<&str>) -> f32 {
    name.and_then(|n| crate::winprint::PrinterDc::open(n).ok())
        .map(|dc| dc.min_margin_mm())
        .unwrap_or(5.0)
}

#[cfg(not(windows))]
pub fn printer_min_margin_mm(_name: Option<&str>) -> f32 {
    5.0
}

/// Colore predefinito della stampante letto dal driver: None se il driver non lo dichiara.
#[cfg(windows)]
pub fn printer_default_color(name: Option<&str>) -> Option<ColorMode> {
    name.and_then(crate::winprint::PrinterDc::default_color)
        .map(|colori| if colori { ColorMode::Color } else { ColorMode::Gray })
}

#[cfg(not(windows))]
pub fn printer_default_color(_name: Option<&str>) -> Option<ColorMode> {
    None
}

/// Esegue la stampa (bloccante: va chiamata in un thread). `notify` serve a svegliare l'interfaccia.
pub fn run(job: Job, cancel: Arc<AtomicBool>, tx: Sender<Msg>, notify: impl Fn()) {
    let msg = match run_inner(&job, &cancel, &tx, &notify) {
        Ok(Some(skipped)) => Msg::Done { skipped },
        Ok(None) => Msg::Cancelled,
        Err(e) => Msg::Error(e),
    };
    let _ = tx.send(msg);
    notify();
}

#[cfg(not(windows))]
fn run_inner(_job: &Job, _cancel: &AtomicBool, _tx: &Sender<Msg>, _notify: &dyn Fn()) -> Result<Option<Vec<String>>, String> {
    Err(crate::i18n::t("La stampa è disponibile solo su Windows.").to_string())
}

/// Crea un PDF con le stesse pagine che andrebbero alla stampante (funziona su tutti i sistemi).
/// Bloccante: va chiamata in un thread. `notify` serve a svegliare l'interfaccia.
pub fn run_pdf(job: Job, dest: PathBuf, cancel: Arc<AtomicBool>, tx: Sender<Msg>, notify: impl Fn()) {
    let msg = match run_pdf_inner(&job, &dest, &cancel, &tx, &notify) {
        Ok(Some(skipped)) => Msg::Done { skipped },
        Ok(None) => Msg::Cancelled,
        Err(e) => Msg::Error(e),
    };
    let _ = tx.send(msg);
    notify();
}

/// Risoluzione delle pagine del PDF: la stessa usata per comporre la stampa.
const PDF_DPI: f32 = 300.0;

fn run_pdf_inner(
    job: &Job,
    dest: &Path,
    cancel: &AtomicBool,
    tx: &Sender<Msg>,
    notify: &dyn Fn(),
) -> Result<Option<Vec<String>>, String> {
    if job.items.is_empty() {
        return Err(crate::i18n::t("Nessuna immagine da stampare.").to_string());
    }
    let px_per_mm = PDF_DPI / 25.4;
    // la pagina del PDF ha lo stesso verso della stampa e dell'anteprima
    let page_mm = sheet_page_mm(job.page_mm, job.orientation);
    let cw = ((page_mm.0 * px_per_mm).round() as i32).max(1);
    let ch = ((page_mm.1 * px_per_mm).round() as i32).max(1);
    let margin = (job.margin_mm * px_per_mm).round() as i32;
    let gap = (job.gap_mm * px_per_mm).round() as i32;
    let photo_px = job.photo_mm.map(|(w, h)| (w * px_per_mm, h * px_per_mm));
    let fail = |e: std::io::Error| crate::i18n::fill(crate::i18n::t("Impossibile creare il PDF: {}"), &[e.to_string()]);

    // si scrive su un temporaneo: annullo o errore non toccano un eventuale PDF esistente
    let mut pdf = crate::pdf::PdfBuilder::create(dest, page_mm).map_err(fail)?;
    // il fronte-retro resta nel PDF: chi lo stampa lo propone come lo si è scelto qui
    pdf.set_duplex(job.duplex);
    let mut skipped: Vec<String> = Vec::new();
    if let Some((cols, rows)) = job.poster {
        if !run_pdf_poster(job, cols, rows, (cw, ch), &mut pdf, cancel, tx, notify)? {
            return Ok(None); // il Drop del builder cancella solo il temporaneo
        }
    } else {
        let repeat = job.repeat.max(1) as usize;
        let per_page = util::cells_per_page(job.per_page, repeat);
        let pages = util::sheet_pages(&job.items, job.per_page, repeat);
        let copies = job.copies.max(1);
        let total = pages.len() * copies as usize;
        let mut done = 0usize;
        for _ in 0..copies {
            for chunk in &pages {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                let (sheet, failed) = compose_sheet(
                    chunk,
                    cw,
                    ch,
                    per_page,
                    job.orientation,
                    margin,
                    gap,
                    photo_px,
                    job.tone,
                    job.color_mode,
                    job.color,
                    job.rgb,
                    job.invert,
                    job.image_place,
                    px_per_mm,
                    job.fill_page,
                    job.custom_overflow,
                );
                add_skipped(&mut skipped, failed);
                pdf.add_page(&sheet).map_err(fail)?;
                done += 1;
                let _ = tx.send(Msg::Progress { done, total });
                notify();
            }
        }
    }
    pdf.finish().map_err(fail)?;
    Ok(Some(skipped))
}

/// Aggiunge i nomi delle foto illeggibili senza ripeterli (copie e ripetizioni
/// farebbero comparire la stessa foto più volte nell'avviso).
fn add_skipped(skipped: &mut Vec<String>, failed: Vec<String>) {
    for name in failed {
        if !skipped.contains(&name) {
            skipped.push(name);
        }
    }
}

/// Pagine del PDF per il poster: la stessa foto distribuita su `cols` x `rows` fogli.
#[allow(clippy::too_many_arguments)]
fn run_pdf_poster(
    job: &Job,
    cols: u32,
    rows: u32,
    (cw, ch): (i32, i32),
    pdf: &mut crate::pdf::PdfBuilder,
    cancel: &AtomicBool,
    tx: &Sender<Msg>,
    notify: &dyn Fn(),
) -> Result<bool, String> {
    let Some((path, rot, crop)) = job.items.first().cloned() else {
        return Err(crate::i18n::t("Nessuna immagine da stampare.").to_string());
    };
    let (cols, rows) = (cols.max(1) as i32, rows.max(1) as i32);
    let (wt, ht) = (cw * cols, ch * rows);
    let img = load_for_print(&path, rot, crop, wt.max(ht) as u32)?;
    let (turn, place) = util::place_photo(util::RectI { x: 0, y: 0, w: wt, h: ht }, img.width(), img.height(), None);
    let img = if turn { img.rotate90() } else { img };
    let mut img = img.resize_exact(place.w as u32, place.h as u32, FilterType::Lanczos3).to_rgb8();
    let gray = want_gray(job.color_mode, &img);
    if gray {
        make_gray(&mut img);
    }
    let lut = util::tone_lut(job.tone.0, job.tone.1);
    let adj = util::ColorAdjust {
        saturation: job.color.0,
        warmth: job.color.1,
        red: job.rgb.0,
        green: job.rgb.1,
        blue: job.rgb.2,
        invert: job.invert,
    };
    let copies = job.copies.max(1);
    let total = (cols * rows) as usize * copies as usize;
    let mut done = 0usize;
    for _ in 0..copies {
        for row in 0..rows {
            for col in 0..cols {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(false);
                }
                let sheet = poster_tile(&img, place, col * cw, row * ch, cw, ch, &lut, adj, gray);
                pdf.add_page(&sheet).map_err(|e| {
                    crate::i18n::fill(crate::i18n::t("Impossibile creare il PDF: {}"), &[e.to_string()])
                })?;
                done += 1;
                let _ = tx.send(Msg::Progress { done, total });
                notify();
            }
        }
    }
    Ok(true)
}

#[cfg(windows)]
fn run_inner(job: &Job, cancel: &AtomicBool, tx: &Sender<Msg>, notify: &dyn Fn()) -> Result<Option<Vec<String>>, String> {
    use crate::winprint::PrinterDc;

    if job.items.is_empty() {
        return Err(crate::i18n::t("Nessuna immagine da stampare.").to_string());
    }
    let forced = match job.orientation {
        Orientation::Auto => None,
        Orientation::Portrait => Some(false),
        Orientation::Landscape => Some(true),
    };
    // il colore scelto viene imposto anche al driver, così stampa come lo si vede in anteprima
    let driver_color = match job.color_mode {
        ColorMode::Color => Some(true),
        ColorMode::Gray => Some(false),
        ColorMode::Auto => None,
    };
    let dc = PrinterDc::open_with(&job.printer, forced, driver_color, Some(job.duplex))?;
    let (pw, ph) = dc.page_px();
    let (dpi_x, _dpi_y) = dc.dpi();
    if pw <= 0 || ph <= 0 || dpi_x <= 0 {
        return Err(crate::i18n::t("La stampante non ha restituito un'area di stampa valida.").to_string());
    }

    // Si compone a max 300 dpi: oltre non serve e si risparmia memoria; la stampante scala il resto.
    let scale = if dpi_x > 300 { 300.0 / dpi_x as f32 } else { 1.0 };
    let cw = ((pw as f32 * scale).round() as i32).max(1);
    let ch = ((ph as f32 * scale).round() as i32).max(1);
    let px_per_mm = dpi_x as f32 * scale / 25.4;
    let margin = (job.margin_mm * px_per_mm).round() as i32;
    let gap = (job.gap_mm * px_per_mm).round() as i32;
    let photo_px = job.photo_mm.map(|(w, h)| (w * px_per_mm, h * px_per_mm));

    if let Some((cols, rows)) = job.poster {
        return run_poster(job, cols, rows, &dc, (cw, ch), (pw, ph), cancel, tx, notify);
    }
    let repeat = job.repeat.max(1) as usize;
    let per_page = util::cells_per_page(job.per_page, repeat);
    let pages = util::sheet_pages(&job.items, job.per_page, repeat);
    let total = pages.len() * job.copies.max(1) as usize;
    dc.start_doc("Visualizzatore Immagini CP")?;

    let mut done = 0usize;
    let mut skipped: Vec<String> = Vec::new();
    // ogni copia ripete tutte le pagine nello stesso ordine
    let order: Vec<&[Item]> = (0..job.copies.max(1)).flat_map(|_| pages.iter().map(|p| p.as_slice())).collect();
    for chunk in order {
        if cancel.load(Ordering::Relaxed) {
            dc.abort_doc();
            return Ok(None);
        }
        let (sheet, failed) = compose_sheet(chunk, cw, ch, per_page, job.orientation, margin, gap, photo_px, job.tone, job.color_mode, job.color, job.rgb, job.invert, job.image_place, px_per_mm, job.fill_page, job.custom_overflow);
        add_skipped(&mut skipped, failed);
        let page_result = (|| -> Result<(), String> {
            dc.start_page()?;
            dc.draw_rgb(sheet.width() as i32, sheet.height() as i32, sheet.as_raw(), pw, ph)?;
            dc.end_page()
        })();
        if let Err(e) = page_result {
            dc.abort_doc();
            return Err(e);
        }
        done += 1;
        let _ = tx.send(Msg::Progress { done, total });
        notify();
    }
    dc.end_doc();
    Ok(Some(skipped))
}

/// Poster: la stessa foto distribuita su cols x rows fogli, uno per posizione, in ordine di lettura.
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn run_poster(
    job: &Job,
    cols: u32,
    rows: u32,
    dc: &crate::winprint::PrinterDc,
    (cw, ch): (i32, i32),
    (pw, ph): (i32, i32),
    cancel: &AtomicBool,
    tx: &Sender<Msg>,
    notify: &dyn Fn(),
) -> Result<Option<Vec<String>>, String> {
    let Some((path, rot, crop)) = job.items.first().cloned() else {
        return Err(crate::i18n::t("Nessuna immagine da stampare.").to_string());
    };
    let (cols, rows) = (cols.max(1) as i32, rows.max(1) as i32);
    // area del poster: tutti i fogli affiancati (ogni foglio è la sua area stampabile)
    let (wt, ht) = (cw * cols, ch * rows);
    let img = load_for_print(&path, rot, crop, wt.max(ht) as u32)?;
    let (turn, place) = util::place_photo(util::RectI { x: 0, y: 0, w: wt, h: ht }, img.width(), img.height(), None);
    let img = if turn { img.rotate90() } else { img };
    let mut img = img.resize_exact(place.w as u32, place.h as u32, FilterType::Lanczos3).to_rgb8();
    let gray = want_gray(job.color_mode, &img);
    if gray {
        make_gray(&mut img);
    }
    let lut = util::tone_lut(job.tone.0, job.tone.1);
    let adj = util::ColorAdjust {
        saturation: job.color.0,
        warmth: job.color.1,
        red: job.rgb.0,
        green: job.rgb.1,
        blue: job.rgb.2,
        invert: job.invert,
    };
    let copies = job.copies.max(1);
    let total = (cols * rows) as usize * copies as usize;
    dc.start_doc("Visualizzatore Immagini CP")?;
    let mut done = 0usize;
    for _ in 0..copies {
        for row in 0..rows {
            for col in 0..cols {
                if cancel.load(Ordering::Relaxed) {
                    dc.abort_doc();
                    return Ok(None);
                }
                let sheet = poster_tile(&img, place, col * cw, row * ch, cw, ch, &lut, adj, gray);
                let page_result = (|| -> Result<(), String> {
                    dc.start_page()?;
                    dc.draw_rgb(sheet.width() as i32, sheet.height() as i32, sheet.as_raw(), pw, ph)?;
                    dc.end_page()
                })();
                if let Err(e) = page_result {
                    dc.abort_doc();
                    return Err(e);
                }
                done += 1;
                let _ = tx.send(Msg::Progress { done, total });
                notify();
            }
        }
    }
    dc.end_doc();
    Ok(Some(Vec::new())) // poster: una sola foto, se è illeggibile il lavoro fallisce prima
}

/// Parte del poster che cade in un foglio. `place` è la foto nel poster, (tx, ty) l'angolo del foglio.
#[cfg_attr(not(windows), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
fn poster_tile(
    img: &RgbImage,
    place: util::RectI,
    tx: i32,
    ty: i32,
    cw: i32,
    ch: i32,
    lut: &[u8; 256],
    adj: util::ColorAdjust,
    gray: bool,
) -> RgbImage {
    let mut out = RgbImage::from_pixel(cw as u32, ch as u32, Rgb([255, 255, 255]));
    let x0 = place.x.max(tx);
    let y0 = place.y.max(ty);
    let x1 = (place.x + place.w).min(tx + cw);
    let y1 = (place.y + place.h).min(ty + ch);
    if x1 <= x0 || y1 <= y0 {
        return out;
    }
    let mut part = imageops::crop_imm(img, (x0 - place.x) as u32, (y0 - place.y) as u32, (x1 - x0) as u32, (y1 - y0) as u32).to_image();
    for px in part.pixels_mut() {
        let [r, g, b] = px.0;
        let (r, g, b) = (lut[r as usize], lut[g as usize], lut[b as usize]);
        px.0 = if gray {
            let y = adj.apply_gray(luma(r, g, b));
            [y, y, y]
        } else {
            adj.apply([r, g, b])
        };
    }
    imageops::overlay(&mut out, &part, (x0 - tx) as i64, (y0 - ty) as i64);
    out
}

/// Compone una pagina intera (RGB) di dimensioni esatte `cw` x `ch`.
/// Le celle senza immagine (ultima pagina o file illeggibili) restano bianche, ma i nomi
/// delle foto illeggibili vengono restituiti insieme alla pagina: chi chiama li riporta
/// all'utente invece di dichiarare un successo pulito con buchi bianchi sulla carta.
#[cfg_attr(not(windows), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub fn compose_sheet(
    chunk: &[Item],
    cw: i32,
    ch: i32,
    per_page: usize,
    orientation: Orientation,
    margin: i32,
    gap: i32,
    photo_px: Option<(f32, f32)>,
    tone: (f32, f32),
    color_mode: ColorMode,
    color: (f32, f32),
    rgb: (f32, f32, f32),
    invert: bool,
    image_place: Option<(f32, f32, f32)>,
    px_per_mm: f32,
    fill_page: bool,
    custom_overflow: bool,
) -> (RgbImage, Vec<String>) {
    // posizionamento manuale: una sola foto, quindi si decodifica a piena risoluzione,
    // così la dimensione in millimetri è la stessa dell'anteprima
    let manual = image_place.filter(|_| chunk.len() == 1);
    // verso della pagina scelta diverso dal foglio del driver: il foglio composto va ruotato,
    // come fanno già le celle della griglia
    let turned = manual.is_some()
        && match orientation {
            Orientation::Landscape => cw < ch,
            Orientation::Portrait => cw > ch,
            Orientation::Auto => false,
        };
    // il posizionamento manuale si misura sulla pagina nel verso scelto
    let (pw, ph) = if turned { (ch, cw) } else { (cw, ch) };
    // lato massimo utile: non serve decodificare più della pagina intera
    let max_side = if manual.is_some() { u32::MAX } else { cw.max(ch).max(1) as u32 };

    // decodifica a gruppi di 4 in parallelo (limita la memoria con 12 o 16 foto per pagina)
    let mut decoded: Vec<Result<DynamicImage, String>> = Vec::with_capacity(chunk.len());
    for group in chunk.chunks(4) {
        let part: Vec<Result<DynamicImage, String>> = std::thread::scope(|s| {
            let handles: Vec<_> = group
                .iter()
                .map(|(path, rot, crop)| {
                    let path = path.clone();
                    let rot = *rot;
                    let crop = *crop;
                    s.spawn(move || load_for_print(&path, rot, crop, max_side))
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_else(|_| Err(crate::i18n::t("errore interno").to_string())))
                .collect()
        });
        decoded.extend(part);
    }

    let dims: Vec<(u32, u32)> = decoded.iter().filter_map(|r| r.as_ref().ok()).map(|i| (i.width(), i.height())).collect();
    let landscape = sheet_landscape(orientation, cw, ch, per_page, margin, gap, &dims, photo_px);

    // celle già nell'orientamento della stampante: stessa geometria dell'anteprima
    let cells = util::page_cells(cw, ch, per_page, landscape, margin, gap);
    let lut = util::tone_lut(tone.0, tone.1);
    let adj = util::ColorAdjust { saturation: color.0, warmth: color.1, red: rgb.0, green: rgb.1, blue: rgb.2, invert };
    // con il posizionamento manuale la pagina composta ha il verso scelto: se il foglio del
    // driver è nell'altro verso, la pagina viene ruotata alla fine
    let mut sheet = RgbaImage::from_pixel(pw as u32, ph as u32, image::Rgba([255, 255, 255, 255]));
    let mut failed: Vec<String> = Vec::new();
    for (i, (img, cell)) in decoded.into_iter().zip(cells.iter()).enumerate() {
        if img.is_err() {
            if let Some((path, _, _)) = chunk.get(i) {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
                failed.push(name);
            }
        }
        if let Ok(img) = img {
            let (turn, r) = if let (Some((ox, oy, zoom)), 0) = (manual, i) {
                (
                    false,
                    util::manual_rect(img.width(), img.height(), px_per_mm, margin, (ox, oy), zoom, (pw, ph)),
                )
            } else if fill_page {
                // riempi foglio: copre tutta la cella, l'eccesso viene tagliato
                util::place_photo_fill(*cell, img.width(), img.height())
            } else if custom_overflow {
                // formato personalizzato anche oltre il foglio, centrato e tagliato
                util::place_photo_custom(*cell, img.width(), img.height(), photo_px)
            } else {
                // ogni foto sceglie il verso che la fa stare più grande nella cella
                util::place_photo(*cell, img.width(), img.height(), photo_px)
            };
            let img = if turn { img.rotate90() } else { img };
            // solo la parte che cade sul foglio: il resto (ingrandimento oltre il
            // foglio, riempi foglio, formato personalizzato grande) viene tagliato,
            // senza comporre in memoria l'immagine intera ingrandita
            let (x0, y0) = (r.x.max(0), r.y.max(0));
            let (x1, y1) = ((r.x + r.w).min(pw), (r.y + r.h).min(ph));
            if x1 <= x0 || y1 <= y0 || r.w <= 0 || r.h <= 0 {
                continue;
            }
            let (iw, ih) = (img.width() as f64, img.height() as f64);
            let sx0 = (((x0 - r.x) as f64 / r.w as f64) * iw).floor().clamp(0.0, iw - 1.0) as u32;
            let sy0 = (((y0 - r.y) as f64 / r.h as f64) * ih).floor().clamp(0.0, ih - 1.0) as u32;
            let sx1 = (((x1 - r.x) as f64 / r.w as f64) * iw).ceil().clamp(sx0 as f64 + 1.0, iw) as u32;
            let sy1 = (((y1 - r.y) as f64 / r.h as f64) * ih).ceil().clamp(sy0 as f64 + 1.0, ih) as u32;
            let img = img.crop_imm(sx0, sy0, sx1 - sx0, sy1 - sy0);
            let gray = want_gray(color_mode, &img.thumbnail(128, 128).to_rgb8());
            let mut small = img.resize_exact((x1 - x0) as u32, (y1 - y0) as u32, FilterType::Lanczos3).to_rgba8();
            for px in small.pixels_mut() {
                let [r, g, b, a] = px.0;
                let (r, g, b) = (lut[r as usize], lut[g as usize], lut[b as usize]);
                px.0 = if gray {
                    let y = adj.apply_gray(luma(r, g, b));
                    [y, y, y, a]
                } else {
                    let [r, g, b] = adj.apply([r, g, b]);
                    [r, g, b, a]
                };
            }
            imageops::overlay(&mut sheet, &small, x0 as i64, y0 as i64);
        }
    }
    let sheet = DynamicImage::ImageRgba8(sheet).to_rgb8();
    // il driver ha il foglio nel verso opposto a quello scelto: si ruota la pagina composta,
    // così l'immagine posizionata a mano resta dove la mostra l'anteprima
    if turned {
        return (image::imageops::rotate90(&sheet), failed);
    }
    (sheet, failed)
}

/// Luminanza (scala di grigi) di un pixel.
#[cfg_attr(not(windows), allow(dead_code))]
fn luma(r: u8, g: u8, b: u8) -> u8 {
    ((r as u32 * 299 + g as u32 * 587 + b as u32 * 114 + 500) / 1000) as u8
}

/// Trasforma l'immagine in scala di grigi.
#[cfg_attr(not(windows), allow(dead_code))]
fn make_gray(img: &mut RgbImage) {
    for px in img.pixels_mut() {
        let y = luma(px.0[0], px.0[1], px.0[2]);
        px.0 = [y, y, y];
    }
}

/// Vero se la foto è (quasi) già in scala di grigi: usato dal modo "Automatico".
#[cfg_attr(not(windows), allow(dead_code))]
fn is_gray(img: &RgbImage) -> bool {
    let total = img.width() as usize * img.height() as usize;
    if total == 0 {
        return true;
    }
    let step = (total / 40000).max(1);
    let mut checked = 0usize;
    let mut colored = 0usize;
    for (i, px) in img.pixels().enumerate() {
        if i % step != 0 {
            continue;
        }
        checked += 1;
        let [r, g, b] = px.0;
        if r.max(g).max(b) - r.min(g).min(b) > 18 {
            colored += 1;
        }
    }
    checked == 0 || colored * 100 <= checked
}

/// Vero se questa foto va stampata in scala di grigi.
#[cfg_attr(not(windows), allow(dead_code))]
fn want_gray(mode: ColorMode, img: &RgbImage) -> bool {
    match mode {
        ColorMode::Color => false,
        ColorMode::Gray => true,
        ColorMode::Auto => is_gray(img),
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn load_for_print(path: &std::path::Path, rot: u8, crop: Option<[f32; 4]>, max_side: u32) -> Result<DynamicImage, String> {
    let mut img = loader::decode(path)?;
    img = match rot % 4 {
        1 => img.rotate90(),
        2 => img.rotate180(),
        3 => img.rotate270(),
        _ => img,
    };
    // ritaglio sull'immagine a piena risoluzione, poi riduzione: così i dettagli restano nitidi
    if let Some(c) = crop {
        let (w, h) = (img.width() as f32, img.height() as f32);
        let x0 = (c[0].clamp(0.0, 1.0) * w).floor() as u32;
        let y0 = (c[1].clamp(0.0, 1.0) * h).floor() as u32;
        let x1 = ((c[2].clamp(0.0, 1.0) * w).ceil() as u32).min(img.width());
        let y1 = ((c[3].clamp(0.0, 1.0) * h).ceil() as u32).min(img.height());
        if x1 > x0 && y1 > y0 {
            img = img.crop_imm(x0, y0, x1 - x0, y1 - y0);
        }
    }
    if img.width().max(img.height()) > max_side {
        img = img.resize(max_side, max_side, FilterType::Triangle);
    }
    Ok(img)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Foto rossa di prova, scritta nella cartella temporanea.
    fn red_photo(name: &str, w: u32, h: u32) -> PathBuf {
        let dir = std::env::temp_dir().join("vicp_tests");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let img = RgbImage::from_pixel(w, h, Rgb([230, 20, 20]));
        img.save(&path).unwrap();
        path
    }

    fn is_red(img: &RgbImage, x: i32, y: i32) -> bool {
        if x < 0 || y < 0 || x >= img.width() as i32 || y >= img.height() as i32 {
            return false;
        }
        let p = img.get_pixel(x as u32, y as u32).0;
        p[0] > 200 && p[1] < 90 && p[2] < 90
    }

    fn is_white(img: &RgbImage, x: i32, y: i32) -> bool {
        let p = img.get_pixel(x as u32, y as u32).0;
        p[0] > 230 && p[1] > 230 && p[2] > 230
    }

    /// Compone una pagina con posizionamento manuale al margine, senza regolazioni.
    fn sheet_manual(path: PathBuf, cw: i32, ch: i32, orientation: Orientation, px_per_mm: f32) -> RgbImage {
        compose_sheet(
            &[(path, 0u8, None)],
            cw,
            ch,
            1,
            orientation,
            50,
            0,
            None,
            (0.0, 0.0),
            ColorMode::Color,
            (0.0, 0.0),
            (0.0, 0.0, 0.0),
            false,
            Some((0.0, 0.0, 1.0)),
            px_per_mm,
            false,
            false,
        )
        .0
    }

    /// Una foto illeggibile non deve sparire in silenzio: la cella resta bianca ma il
    /// nome del file viene restituito, così il messaggio finale può avvisare l'utente.
    #[test]
    fn unreadable_photo_is_reported_not_silent() {
        let missing = std::env::temp_dir().join("vicp_tests").join("non_esiste_piu.jpg");
        let good = red_photo("rossa_ok.png", 100, 80);
        let (sheet, failed) = compose_sheet(
            &[(good, 0u8, None), (missing, 0u8, None)],
            800,
            600,
            2,
            Orientation::Portrait,
            40,
            20,
            None,
            (0.0, 0.0),
            ColorMode::Color,
            (0.0, 0.0),
            (0.0, 0.0, 0.0),
            false,
            None,
            10.0,
            false,
            false,
        );
        assert_eq!(failed, vec!["non_esiste_piu.jpg".to_string()]);
        assert_eq!((sheet.width(), sheet.height()), (800, 600));
    }

    #[test]
    fn landscape_page_is_the_portrait_page_turned() {
        assert_eq!(sheet_page_mm((210.0, 297.0), Orientation::Landscape), (297.0, 210.0));
        assert_eq!(sheet_page_mm((210.0, 297.0), Orientation::Portrait), (210.0, 297.0));
        // area già orizzontale: il verso verticale la gira
        assert_eq!(sheet_page_mm((297.0, 210.0), Orientation::Portrait), (210.0, 297.0));
        assert_eq!(sheet_page_mm((297.0, 210.0), Orientation::Landscape), (297.0, 210.0));
        assert_eq!(sheet_page_mm((210.0, 297.0), Orientation::Auto), (210.0, 297.0));
    }

    #[test]
    fn landscape_manual_placement_follows_the_page() {
        // driver con foglio verticale (210x297 mm a 10 px/mm), scelta orizzontale
        let (cw, ch) = (2100, 2970);
        let photo = red_photo("rossa_orizzontale.png", 300, 150);
        let sheet = sheet_manual(photo, cw, ch, Orientation::Landscape, 10.0);
        // la pagina resta il foglio del driver
        assert_eq!((sheet.width(), sheet.height()), (cw as u32, ch as u32));
        // la foto sta in alto a sinistra della pagina orizzontale: ruotando la pagina
        // cade in alto a destra del foglio verticale
        assert!(is_red(&sheet, cw - 100, 80), "foto non in alto a destra");
        assert!(is_white(&sheet, 80, 80), "la foto non deve stare in alto a sinistra");
        assert!(is_white(&sheet, 80, ch - 80), "la foto non deve stare in basso a sinistra");
    }

    #[test]
    fn portrait_manual_placement_is_not_turned() {
        let (cw, ch) = (2100, 2970);
        let photo = red_photo("rossa_verticale.png", 300, 150);
        let sheet = sheet_manual(photo, cw, ch, Orientation::Portrait, 10.0);
        assert!(is_red(&sheet, 80, 80));
        assert!(is_white(&sheet, cw - 80, 80));
    }

    #[test]
    fn landscape_manual_placement_on_landscape_driver_is_not_turned() {
        // driver già orizzontale: nessuna rotazione, la foto resta in alto a sinistra
        let (cw, ch) = (2970, 2100);
        let photo = red_photo("rossa_driver_orizzontale.png", 300, 150);
        let sheet = sheet_manual(photo, cw, ch, Orientation::Landscape, 10.0);
        assert_eq!((sheet.width(), sheet.height()), (cw as u32, ch as u32));
        assert!(is_red(&sheet, 80, 80));
        assert!(is_white(&sheet, cw - 80, 80));
    }

    #[test]
    fn fill_sheet_square_photo_covers_whole_a4() {
        // foto quadrata, A4 verticale a 10 px/mm, riempi foglio: nessun bianco
        // ai bordi, l'eccesso sopra/sotto è tagliato
        let photo = red_photo("rossa_quadrata_riempi.png", 400, 400);
        let (sheet, _) = compose_sheet(
            &[(photo, 0u8, None)], 2100, 2970, 1, Orientation::Portrait, 0, 0, None,
            (0.0, 0.0), ColorMode::Color, (0.0, 0.0), (0.0, 0.0, 0.0), false, None, 10.0, true, false,
        );
        for (x, y) in [(0, 0), (2099, 0), (0, 2969), (2099, 2969), (1050, 1485)] {
            assert!(is_red(&sheet, x, y), "bianco a {x},{y}");
        }
    }

    #[test]
    fn manual_zoom_beyond_sheet_prints_the_chosen_part() {
        // foto 300x150 px a 10 px/mm (dimensione naturale 25,4x12,7 mm), zoom 20x:
        // molto più grande del foglio; spostata in negativo si stampa la parte scelta
        let photo = red_photo("rossa_zoom_oltre.png", 300, 150);
        let (sheet, _) = compose_sheet(
            &[(photo, 0u8, None)], 2100, 2970, 1, Orientation::Portrait, 0, 0, None,
            (0.0, 0.0), ColorMode::Color, (0.0, 0.0), (0.0, 0.0, 0.0), false,
            Some((-100.0, -50.0, 20.0)), 10.0, false, false,
        );
        assert!(is_red(&sheet, 0, 0));
        assert!(is_red(&sheet, 2099, 2969));
    }
}

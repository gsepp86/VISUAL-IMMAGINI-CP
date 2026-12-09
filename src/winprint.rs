//! Stampa su Windows tramite GDI, senza dipendenze esterne (solo chiamate dirette alle DLL di sistema).
//! Usa la stampante scelta con le sue impostazioni predefinite (formato carta, qualità).

use std::ffi::c_void;
use std::ptr::null;

const HORZRES: i32 = 8;
const VERTRES: i32 = 10;
const LOGPIXELSX: i32 = 88;
const LOGPIXELSY: i32 = 90;
const PHYSICALWIDTH: i32 = 110;
const PHYSICALHEIGHT: i32 = 111;
const PHYSICALOFFSETX: i32 = 112;
const PHYSICALOFFSETY: i32 = 113;
const PRINTER_ENUM_LOCAL: u32 = 2;
const PRINTER_ENUM_CONNECTIONS: u32 = 4;
const DIB_RGB_COLORS: u32 = 0;
const SRCCOPY: u32 = 0x00CC_0020;
const DM_ORIENTATION: u32 = 0x0000_0001;
const DM_COLOR_FIELD: u32 = 0x0000_0800;
const DM_DUPLEX_FIELD: u32 = 0x0000_1000;
const DM_IN_BUFFER: u32 = 8;
const DM_OUT_BUFFER: u32 = 2;
const DMORIENT_PORTRAIT: i16 = 1;
const DMORIENT_LANDSCAPE: i16 = 2;
const DMCOLOR_MONOCHROME: i16 = 1;
const DMCOLOR_COLOR: i16 = 2;
const DMDUP_SIMPLEX: i16 = 1;
const DMDUP_VERTICAL: i16 = 2;
const DMDUP_HORIZONTAL: i16 = 3;
// posizione dei campi nella struttura DEVMODEW di Windows
const DM_FIELDS_OFFSET: usize = 72;
const DM_ORIENTATION_OFFSET: usize = 76;
const DM_COLOR_OFFSET: usize = 92;
const DM_DUPLEX_OFFSET: usize = 94;

#[repr(C)]
struct DocInfoW {
    cb_size: i32,
    doc_name: *const u16,
    output: *const u16,
    datatype: *const u16,
    fw_type: u32,
}

#[repr(C)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    x_pels_per_meter: i32,
    y_pels_per_meter: i32,
    clr_used: u32,
    clr_important: u32,
}

#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [u32; 1],
}

#[repr(C)]
struct PrinterInfo4W {
    name: *mut u16,
    server: *mut u16,
    attributes: u32,
}

#[link(name = "winspool")]
extern "system" {
    fn GetDefaultPrinterW(buffer: *mut u16, size: *mut u32) -> i32;
    fn OpenPrinterW(name: *const u16, handle: *mut isize, defaults: *const c_void) -> i32;
    fn ClosePrinter(handle: isize) -> i32;
    fn GetPrinterW(handle: isize, level: u32, buf: *mut u8, cb: u32, needed: *mut u32) -> i32;
    fn EnumPrintersW(
        flags: u32,
        name: *const u16,
        level: u32,
        buf: *mut u8,
        cb: u32,
        needed: *mut u32,
        returned: *mut u32,
    ) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateDCW(driver: *const u16, device: *const u16, port: *const u16, devmode: *const c_void) -> isize;
    fn DeleteDC(hdc: isize) -> i32;
    fn GetDeviceCaps(hdc: isize, index: i32) -> i32;
    fn StartDocW(hdc: isize, info: *const DocInfoW) -> i32;
    fn EndDoc(hdc: isize) -> i32;
    fn AbortDoc(hdc: isize) -> i32;
    fn StartPage(hdc: isize) -> i32;
    fn EndPage(hdc: isize) -> i32;
    fn StretchDIBits(
        hdc: isize,
        x_dest: i32,
        y_dest: i32,
        dest_w: i32,
        dest_h: i32,
        x_src: i32,
        y_src: i32,
        src_w: i32,
        src_h: i32,
        bits: *const c_void,
        info: *const BitmapInfo,
        usage: u32,
        rop: u32,
    ) -> i32;
}

#[link(name = "winspool")]
extern "system" {
    fn DocumentPropertiesW(
        hwnd: isize,
        printer: *const u16,
        device: *const u16,
        output: *mut u8,
        input: *const u8,
        mode: u32,
    ) -> i32;
}

/// Colore dichiarato in una DEVMODE: conta solo se il campo dmColor è davvero valorizzato.
unsafe fn color_from_devmode(dm: *const u8) -> Option<bool> {
    let fields = *(dm.add(DM_FIELDS_OFFSET) as *const u32);
    if fields & DM_COLOR_FIELD == 0 {
        return None;
    }
    match *(dm.add(DM_COLOR_OFFSET) as *const i16) {
        DMCOLOR_COLOR => Some(true),
        DMCOLOR_MONOCHROME => Some(false),
        _ => None,
    }
}

/// DEVMODE predefinita della coda di stampa: prima quella dell'utente (livello 9),
/// poi quella del computer (livello 8). Sono le stesse che mostra il driver.
unsafe fn devmode_color_from_queue(name: *const u16, level: u32) -> Option<bool> {
    let mut handle: isize = 0;
    if OpenPrinterW(name, &mut handle, null()) == 0 {
        return None;
    }
    let mut found = None;
    let mut needed: u32 = 0;
    GetPrinterW(handle, level, std::ptr::null_mut(), 0, &mut needed);
    if (needed as usize) > std::mem::size_of::<*const u8>() {
        let mut buf = vec![0u64; (needed as usize + 7) / 8];
        if GetPrinterW(handle, level, buf.as_mut_ptr() as *mut u8, needed, &mut needed) != 0 {
            // PRINTER_INFO_9W / PRINTER_INFO_8W: un solo puntatore alla DEVMODE
            let dm = *(buf.as_ptr() as *const *const u8);
            if !dm.is_null() {
                found = color_from_devmode(dm);
            }
        }
    }
    ClosePrinter(handle);
    found
}

/// Ultimo ripiego: il nome della coda dichiara il bianco e nero (es. "B/N", "Mono").
fn name_says_mono(printer: &str) -> Option<bool> {
    let n = printer.to_lowercase().replace(' ', "");
    const MONO_HINTS: [&str; 8] = [
        "b/n",
        "b&n",
        "black/white",
        "blackandwhite",
        "mono",
        "grigi",
        "grayscale",
        "greyscale",
    ];
    if MONO_HINTS.iter().any(|k| n.contains(k)) {
        Some(false)
    } else {
        None
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn wide_ptr_to_string(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *p.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
}

/// Elenco delle stampanti installate e nome di quella predefinita.
pub fn list_printers() -> (Vec<String>, Option<String>) {
    let mut names: Vec<String> = Vec::new();
    unsafe {
        let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
        let mut needed: u32 = 0;
        let mut returned: u32 = 0;
        // prima chiamata: serve solo a sapere quanto spazio occorre
        EnumPrintersW(flags, null(), 4, std::ptr::null_mut(), 0, &mut needed, &mut returned);
        if needed > 0 {
            // buffer di u64 per garantire l'allineamento a 8 byte
            let mut buf = vec![0u64; (needed as usize + 7) / 8];
            let ok = EnumPrintersW(
                flags,
                null(),
                4,
                buf.as_mut_ptr() as *mut u8,
                needed,
                &mut needed,
                &mut returned,
            );
            if ok != 0 {
                let infos = std::slice::from_raw_parts(buf.as_ptr() as *const PrinterInfo4W, returned as usize);
                for info in infos {
                    let n = wide_ptr_to_string(info.name);
                    if !n.is_empty() {
                        names.push(n);
                    }
                }
            }
        }
    }
    names.sort_by_key(|n| n.to_lowercase());

    let mut default_name = None;
    unsafe {
        let mut buf = vec![0u16; 512];
        let mut size: u32 = 512;
        if GetDefaultPrinterW(buf.as_mut_ptr(), &mut size) != 0 {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
            let n = String::from_utf16_lossy(&buf[..len]);
            if !n.is_empty() {
                default_name = Some(n);
            }
        }
    }
    (names, default_name)
}

/// Contesto di stampa (HDC) di una stampante. Si chiude da solo quando esce di scope.
pub struct PrinterDc {
    hdc: isize,
}

impl PrinterDc {
    pub fn open(printer: &str) -> Result<Self, String> {
        let driver = wide("WINSPOOL");
        let device = wide(printer);
        let hdc = unsafe { CreateDCW(driver.as_ptr(), device.as_ptr(), null(), null()) };
        if hdc == 0 {
            Err(crate::i18n::fill(
                crate::i18n::t("Impossibile aprire la stampante \"{}\"."),
                &[printer.to_string()],
            ))
        } else {
            Ok(PrinterDc { hdc })
        }
    }

    /// Area stampabile in pixel del dispositivo.
    pub fn page_px(&self) -> (i32, i32) {
        unsafe { (GetDeviceCaps(self.hdc, HORZRES), GetDeviceCaps(self.hdc, VERTRES)) }
    }

    /// Area stampabile in millimetri (per l'anteprima reale).
    pub fn printable_mm(&self) -> (f32, f32) {
        let (w, h) = self.page_px();
        let (dx, dy) = self.dpi();
        if dx <= 0 || dy <= 0 {
            return (210.0, 297.0);
        }
        (w as f32 / dx as f32 * 25.4, h as f32 / dy as f32 * 25.4)
    }

    /// Margine minimo non stampabile della stampante in mm (il lato più grande tra i quattro).
    pub fn min_margin_mm(&self) -> f32 {
        let (dx, dy) = self.dpi();
        if dx <= 0 || dy <= 0 {
            return 5.0;
        }
        let (area_w, area_h) = self.page_px();
        let (phys_w, phys_h, off_x, off_y) = unsafe {
            (
                GetDeviceCaps(self.hdc, PHYSICALWIDTH),
                GetDeviceCaps(self.hdc, PHYSICALHEIGHT),
                GetDeviceCaps(self.hdc, PHYSICALOFFSETX),
                GetDeviceCaps(self.hdc, PHYSICALOFFSETY),
            )
        };
        let left = off_x.max(0);
        let top = off_y.max(0);
        let right = (phys_w - area_w - off_x).max(0);
        let bottom = (phys_h - area_h - off_y).max(0);
        let mm_x = left.max(right) as f32 / dx as f32 * 25.4;
        let mm_y = top.max(bottom) as f32 / dy as f32 * 25.4;
        mm_x.max(mm_y)
    }

    /// Colore predefinito del driver: Some(true) = colori, Some(false) = bianco e nero, None = non dichiarato.
    pub fn default_color(printer: &str) -> Option<bool> {
        let name = wide(printer);
        unsafe {
            // 1) preferenze predefinite della coda, nell'ordine in cui le mostra il driver
            for level in [9u32, 8] {
                if let Some(found) = devmode_color_from_queue(name.as_ptr(), level) {
                    return Some(found);
                }
            }
            // 2) driver che non espone la DEVMODE predefinita: gliela si chiede
            let size = DocumentPropertiesW(0, null(), name.as_ptr(), std::ptr::null_mut(), null(), 0);
            if size > 0 {
                let mut buf = vec![0u64; (size as usize + 7) / 8];
                let dm = buf.as_mut_ptr() as *mut u8;
                if DocumentPropertiesW(0, null(), name.as_ptr(), dm, null(), DM_OUT_BUFFER) == 1 {
                    if let Some(found) = color_from_devmode(dm) {
                        return Some(found);
                    }
                }
            }
            // 3) coda che dichiara il bianco e nero solo nel nome (es. "... B/N STANDARD")
            name_says_mono(printer)
        }
    }

    /// Apre la stampante imponendo al driver le preferenze scelte:
    /// verso della carta (Some(true) = orizzontale), colore (Some(true) = colori) e
    /// fronte-retro; None lascia la preferenza predefinita del driver.
    pub fn open_with(
        printer: &str,
        landscape: Option<bool>,
        color: Option<bool>,
        duplex: Option<crate::print::Duplex>,
    ) -> Result<Self, String> {
        if landscape.is_none() && color.is_none() && duplex.is_none() {
            return Self::open(printer);
        }
        let name = wide(printer);
        let driver = wide("WINSPOOL");
        unsafe {
            // hPrinter si passa NULL e il nome della coda come dispositivo: è il modo
            // documentato di leggere la DEVMODE corrente di una stampante
            let size = DocumentPropertiesW(0, null(), name.as_ptr(), std::ptr::null_mut(), null(), 0);
            if size > 0 {
                let mut buf = vec![0u64; (size as usize + 7) / 8];
                let dm = buf.as_mut_ptr() as *mut u8;
                if DocumentPropertiesW(0, null(), name.as_ptr(), dm, null(), DM_OUT_BUFFER) == 1 {
                    if let Some(land) = landscape {
                        let orient: i16 = if land { DMORIENT_LANDSCAPE } else { DMORIENT_PORTRAIT };
                        *(dm.add(DM_FIELDS_OFFSET) as *mut u32) |= DM_ORIENTATION;
                        *(dm.add(DM_ORIENTATION_OFFSET) as *mut i16) = orient;
                    }
                    if let Some(colori) = color {
                        let mode: i16 = if colori { DMCOLOR_COLOR } else { DMCOLOR_MONOCHROME };
                        *(dm.add(DM_FIELDS_OFFSET) as *mut u32) |= DM_COLOR_FIELD;
                        *(dm.add(DM_COLOR_OFFSET) as *mut i16) = mode;
                    }
                    if let Some(dup) = duplex {
                        // DMDUP_VERTICAL = si legge come un libro (lato lungo),
                        // DMDUP_HORIZONTAL = si legge come un calendario (lato corto)
                        let mode: i16 = match dup {
                            crate::print::Duplex::Off => DMDUP_SIMPLEX,
                            crate::print::Duplex::LongEdge => DMDUP_VERTICAL,
                            crate::print::Duplex::ShortEdge => DMDUP_HORIZONTAL,
                        };
                        *(dm.add(DM_FIELDS_OFFSET) as *mut u32) |= DM_DUPLEX_FIELD;
                        *(dm.add(DM_DUPLEX_OFFSET) as *mut i16) = mode;
                    }
                    if DocumentPropertiesW(0, null(), name.as_ptr(), dm, dm, DM_IN_BUFFER | DM_OUT_BUFFER) == 1 {
                        let hdc = CreateDCW(driver.as_ptr(), name.as_ptr(), null(), dm as *const c_void);
                        if hdc != 0 {
                            return Ok(PrinterDc { hdc });
                        }
                    }
                }
            }
        }
        // il driver non ha accettato le preferenze: si usa la stampante così com'è
        Self::open(printer)
    }

    /// Risoluzione (dpi) in orizzontale e verticale.
    pub fn dpi(&self) -> (i32, i32) {
        unsafe { (GetDeviceCaps(self.hdc, LOGPIXELSX), GetDeviceCaps(self.hdc, LOGPIXELSY)) }
    }

    pub fn start_doc(&self, title: &str) -> Result<(), String> {
        let name = wide(title);
        let info = DocInfoW {
            cb_size: std::mem::size_of::<DocInfoW>() as i32,
            doc_name: name.as_ptr(),
            output: null(),
            datatype: null(),
            fw_type: 0,
        };
        let r = unsafe { StartDocW(self.hdc, &info) };
        if r > 0 {
            Ok(())
        } else {
            Err(crate::i18n::t("La stampante ha rifiutato il documento (StartDoc).").to_string())
        }
    }

    pub fn start_page(&self) -> Result<(), String> {
        if unsafe { StartPage(self.hdc) } > 0 {
            Ok(())
        } else {
            Err(crate::i18n::t("Impossibile iniziare la pagina (StartPage).").to_string())
        }
    }

    pub fn end_page(&self) -> Result<(), String> {
        if unsafe { EndPage(self.hdc) } > 0 {
            Ok(())
        } else {
            Err(crate::i18n::t("Impossibile chiudere la pagina (EndPage).").to_string())
        }
    }

    pub fn end_doc(&self) {
        unsafe {
            EndDoc(self.hdc);
        }
    }

    pub fn abort_doc(&self) {
        unsafe {
            AbortDoc(self.hdc);
        }
    }

    /// Disegna un'immagine RGB (3 byte per pixel, righe consecutive senza padding)
    /// riempiendo `dest_w` x `dest_h` pixel della pagina a partire dall'angolo in alto a sinistra.
    pub fn draw_rgb(&self, w: i32, h: i32, rgb: &[u8], dest_w: i32, dest_h: i32) -> Result<(), String> {
        if w <= 0 || h <= 0 || rgb.len() < (w as usize) * (h as usize) * 3 {
            return Err(crate::i18n::t("Immagine di stampa non valida.").to_string());
        }
        // GDI vuole BGR con righe allineate a 4 byte
        let stride = ((w as usize) * 3 + 3) & !3;
        let mut bgr = vec![0u8; stride * h as usize];
        for y in 0..h as usize {
            let src = &rgb[y * w as usize * 3..(y + 1) * w as usize * 3];
            let dst = &mut bgr[y * stride..y * stride + w as usize * 3];
            for (d, s) in dst.chunks_exact_mut(3).zip(src.chunks_exact(3)) {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
            }
        }
        let info = BitmapInfo {
            header: BitmapInfoHeader {
                size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                width: w,
                height: -h, // negativo = righe dall'alto verso il basso
                planes: 1,
                bit_count: 24,
                compression: 0, // BI_RGB
                size_image: 0,
                x_pels_per_meter: 0,
                y_pels_per_meter: 0,
                clr_used: 0,
                clr_important: 0,
            },
            colors: [0],
        };
        let r = unsafe {
            StretchDIBits(
                self.hdc,
                0,
                0,
                dest_w,
                dest_h,
                0,
                0,
                w,
                h,
                bgr.as_ptr() as *const c_void,
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            )
        };
        if r > 0 {
            Ok(())
        } else {
            Err(crate::i18n::t("La stampante non ha accettato l'immagine (StretchDIBits).").to_string())
        }
    }
}

impl Drop for PrinterDc {
    fn drop(&mut self) {
        unsafe {
            DeleteDC(self.hdc);
        }
    }
}

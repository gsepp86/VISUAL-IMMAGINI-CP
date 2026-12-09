//! Scrittura di un PDF con una pagina per foglio stampato, senza dipendenze esterne.
//! Ogni pagina è la stessa immagine che andrebbe alla stampante, salvata in JPEG ad alta qualità
//! e messa su un foglio delle stesse dimensioni (area stampabile della stampante scelta).

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use crate::print::Duplex;
use image::codecs::jpeg::JpegEncoder;
use image::RgbImage;

/// Oggetto 1: lista delle pagine. Oggetto 2: catalogo. Le pagine partono dall'oggetto 3.
const PAGES_ID: usize = 1;
const CATALOG_ID: usize = 2;

/// Punti tipografici per millimetro (le pagine PDF si misurano in punti).
const PT_PER_MM: f32 = 72.0 / 25.4;
/// Qualità della JPEG dentro al PDF: alta, ma i file restano leggeri.
const JPEG_QUALITY: u8 = 92;

/// PDF in costruzione: si aggiungono le pagine una alla volta, poi si chiude con `finish`.
pub struct PdfBuilder {
    file: BufWriter<File>,
    /// posizione corrente nel file (serve alla tabella xref)
    pos: u64,
    /// posizione di ogni oggetto, per numero di oggetto
    offsets: Vec<u64>,
    page_w: f32,
    page_h: f32,
    pages: usize,
    /// fronte-retro dichiarato nel catalogo (lo usano i programmi che stampano il PDF)
    duplex: Duplex,
}

impl PdfBuilder {
    /// Inizia un PDF con fogli di `page_mm` millimetri (larghezza, altezza).
    pub fn create(path: &Path, page_mm: (f32, f32)) -> io::Result<Self> {
        let file = File::create(path)?;
        let mut pdf = PdfBuilder {
            file: BufWriter::new(file),
            pos: 0,
            offsets: vec![0],
            page_w: round2(page_mm.0.max(10.0) * PT_PER_MM),
            page_h: round2(page_mm.1.max(10.0) * PT_PER_MM),
            pages: 0,
            duplex: Duplex::Off,
        };
        pdf.put(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n")?;
        Ok(pdf)
    }

    /// Dichiara il fronte-retro: il PDF resta lo stesso, cambia solo la preferenza di stampa.
    pub fn set_duplex(&mut self, duplex: Duplex) {
        self.duplex = duplex;
    }

    fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file.write_all(bytes)?;
        self.pos += bytes.len() as u64;
        Ok(())
    }

    fn object(&mut self, id: usize, body: &[u8]) -> io::Result<()> {
        if self.offsets.len() <= id {
            self.offsets.resize(id + 1, 0);
        }
        self.offsets[id] = self.pos;
        self.put(format!("{} 0 obj\n", id).as_bytes())?;
        self.put(body)?;
        self.put(b"\nendobj\n")
    }

    /// Primo numero libero: le pagine occupano 3 oggetti ciascuna a partire da questo.
    fn first_page_id(&self) -> usize {
        3 + self.pages * 3
    }

    /// Aggiunge una pagina con l'immagine a tutta pagina.
    pub fn add_page(&mut self, img: &RgbImage) -> io::Result<()> {
        let mut jpeg = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY);
        encoder
            .encode_image(img)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;

        let (w, h) = (img.width().max(1), img.height().max(1));
        let base = self.first_page_id();
        let (page_id, image_id, content_id) = (base, base + 1, base + 2);

        let page = format!(
            "<< /Type /Page /Parent {} 0 R /MediaBox [0 0 {} {}] /Resources << /XObject << /Im0 {} 0 R >> >> /Contents {} 0 R >>",
            PAGES_ID,
            num(self.page_w),
            num(self.page_h),
            image_id,
            content_id
        );
        self.object(page_id, page.as_bytes())?;

        let mut image = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
            w,
            h,
            jpeg.len()
        )
        .into_bytes();
        image.extend_from_slice(&jpeg);
        image.extend_from_slice(b"\nendstream");
        self.object(image_id, &image)?;

        let content = format!("q {} 0 0 {} 0 0 cm /Im0 Do Q\n", num(self.page_w), num(self.page_h));
        let stream = format!("<< /Length {} >>\nstream\n{}endstream", content.len(), content);
        self.object(content_id, stream.as_bytes())?;

        self.pages += 1;
        Ok(())
    }

    /// Scrive l'indice e chiude il file.
    pub fn finish(mut self) -> io::Result<()> {
        let kids: String = (0..self.pages)
            .map(|i| format!("{} 0 R", 3 + i * 3))
            .collect::<Vec<_>>()
            .join(" ");
        let pages = format!("<< /Type /Pages /Count {} /Kids [{}] >>", self.pages, kids);
        self.object(PAGES_ID, pages.as_bytes())?;
        // fronte-retro: preferenza letta dai programmi che stampano il PDF
        let duplex = match self.duplex {
            Duplex::Off => "",
            Duplex::LongEdge => " /ViewerPreferences << /Duplex /DuplexFlipLongEdge >>",
            Duplex::ShortEdge => " /ViewerPreferences << /Duplex /DuplexFlipShortEdge >>",
        };
        let catalog = format!("<< /Type /Catalog /Pages {} 0 R{} >>", PAGES_ID, duplex);
        self.object(CATALOG_ID, catalog.as_bytes())?;

        let xref_pos = self.pos;
        let size = self.first_page_id();
        self.put(b"xref\n")?;
        self.put(format!("0 {}\n", size).as_bytes())?;
        self.put(b"0000000000 65535 f \n")?;
        for id in 1..size {
            let offset = self.offsets.get(id).copied().unwrap_or(0);
            self.put(format!("{:010} 00000 n \n", offset).as_bytes())?;
        }
        self.put(
            format!(
                "trailer\n<< /Size {} /Root {} 0 R >>\nstartxref\n{}\n%%EOF\n",
                size, CATALOG_ID, xref_pos
            )
            .as_bytes(),
        )?;
        self.file.flush()
    }
}

fn round2(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

/// Numero con due decimali e punto decimale, come richiede il PDF.
fn num(v: f32) -> String {
    let s = format!("{:.2}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    if s.is_empty() {
        "0".to_string()
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Il PDF deve avere le pagine giuste e un indice (xref) coerente, altrimenti non si apre.
    #[test]
    fn writes_a_valid_pdf() {
        let dir = std::env::temp_dir().join(format!("vic-pdf-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("prova.pdf");
        let img = RgbImage::from_pixel(8, 6, image::Rgb([200, 30, 10]));
        let mut pdf = PdfBuilder::create(&path, (210.0, 297.0)).unwrap();
        pdf.add_page(&img).unwrap();
        pdf.add_page(&img).unwrap();
        pdf.finish().unwrap();

        let data = std::fs::read(&path).unwrap();
        assert!(data.starts_with(b"%PDF-1.4"));
        assert!(data.ends_with(b"%%EOF\n"));
        let text = String::from_utf8_lossy(&data);
        assert!(text.contains("/Type /Pages /Count 2"));
        assert!(text.contains("/MediaBox [0 0 595.28 841.89]"));
        // startxref deve puntare proprio alla tabella xref
        let key = b"startxref\n";
        let at = data.windows(key.len()).rposition(|w| w == key).expect("startxref");
        let digits: Vec<u8> = data[at + key.len()..].iter().copied().take_while(|b| b.is_ascii_digit()).collect();
        let offset: usize = String::from_utf8(digits).unwrap().parse().unwrap();
        assert_eq!(&data[offset..offset + 4], b"xref");
        // dentro al file c'è una JPEG vera, decodificabile
        let soi = data.windows(2).position(|w| w == [0xFF, 0xD8]).expect("JPEG nel PDF");
        let jpeg = image::load_from_memory(&data[soi..]).expect("JPEG valida");
        assert_eq!((jpeg.width(), jpeg.height()), (8, 6));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Il fronte-retro scelto deve arrivare nel catalogo del PDF; spento non deve esserci.
    #[test]
    fn writes_duplex_preference() {
        let dir = std::env::temp_dir().join(format!("vic-pdf-duplex-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let img = RgbImage::from_pixel(8, 6, image::Rgb([20, 120, 200]));
        let mut build = |file: &str, duplex: Option<Duplex>| {
            let path = dir.join(file);
            let mut pdf = PdfBuilder::create(&path, (210.0, 297.0)).unwrap();
            if let Some(d) = duplex {
                pdf.set_duplex(d);
            }
            pdf.add_page(&img).unwrap();
            pdf.finish().unwrap();
            String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned()
        };
        assert!(build("lungo.pdf", Some(Duplex::LongEdge)).contains("/Duplex /DuplexFlipLongEdge"));
        assert!(build("corto.pdf", Some(Duplex::ShortEdge)).contains("/Duplex /DuplexFlipShortEdge"));
        assert!(!build("fronte.pdf", None).contains("/Duplex"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

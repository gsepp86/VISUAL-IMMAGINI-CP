# Visualizzatore Immagini CP

## Anteprima

![Interfaccia del Visualizzatore Immagini CP](docs/screenshots/interfaccia.png)

Lettore immagini opensource creato da Peppe CP in collaborazione con IA.

Semplice come il Visualizzatore foto di Windows 7, ma moderno e veloce. Scritto in Rust.
Interfaccia ingrandita per essere comoda anche sui monitor ad alta risoluzione.

### Se vuoi contribuire al mio lavoro visto il tempo che ti farò risparmiare quando stampi tanti file ti lascio in basso il pulsante per contribuire anche con una piccola donazione simbolica visto che una app così utile gratis per sempre non la trovi ovunque apprezzo il gesto ;-)

Se vuoi sostenere il mio lavoro, premi il pulsante qui sotto per donare una somma a tua scelta. Ti ringrazio se sostieni i miei progetti!

<a href="https://paypal.me/PeppeCP"><img src="https://img.shields.io/badge/Donate-PayPal-blue.svg?logo=paypal&style=for-the-badge" alt="Donate via PayPal" width="220"></a>

In questa nuova build è stato aggiunto il supporto in inglese (attualmente supporta italiano e inglese)

## Novità della 3.8.2

- **Tastiera nelle finestre**: **Invio** conferma l'azione principale (per esempio Stampa), **Esc** annulla o chiude, **Tab** e **Maiusc+Tab** si spostano tra campi e pulsanti. Invio non scarta mai i ritagli da solo; Impostazioni, Info e Ritagli sono ora finestre modali con pulsante Chiudi.

## Funzioni

- **Interfaccia a schede** nella barra del titolo (Ctrl+O apre in una nuova scheda, Ctrl+W la chiude)
- **Pulsanti nella barra del titolo**: precedente, successiva, ruota, stampa, stampa tutto
- **Anteprima di stampa reale e nitida**: mostra la prima pagina come verrà stampata (foto vere, ritaglio, rotazione, margini, formato foto e area stampabile della stampante), con le foto in alta risoluzione e filtro con mipmap anche quando sono piccole
- **PDF dalla finestra di stampa**: "Salva come PDF…" crea un PDF con le stesse pagine che andrebbero alla stampante (foto, ritaglio, rotazione, margini, formato, poster e regolazione chiaro/scuro e contrasto), a 300 dpi. Non serve una stampante.
- **Anteprima dinamica** dei file successivi nella striscia in basso (si può nascondere da Vista)
- **Stampa N-in-1**: 1, 2, 4, 6, 8, 9, 12, 16 immagini per pagina, orientamento, margini, spazio tra le foto
- **Fronte-retro**: stampa su entrambi i lati del foglio, rilegato sul lato lungo (orizzontale, come un libro) o sul lato corto (verticale, come un calendario)
- **Ritaglio libero** (tasto C o icona della barra): trascina angoli, lati o l'interno; Invio applica, Esc annulla. Il ritaglio entra nella stampa.
- **Orientamento automatico**: per ogni foto sceglie il verso migliore, e il foglio si orienta da solo
- **Colori di stampa**: colori, bianco e nero (scala di grigi) o automatico (grigio solo per le foto già in grigio), anche nell'anteprima; la scelta parte sempre dal colore predefinito del driver della stampante selezionata
- **Impostazioni**: lingua italiana o inglese, tema chiaro/scuro (con bordi e sfondi studiati per il contrasto in entrambi i temi) e stampante da proporre all'apertura della stampa (predefinita di Windows, ultima utilizzata o una stampante specifica)
- **Finestra di stampa spostabile**: si trascina dalla barra del titolo e resta dove la si lascia
- **Regolazione foto**: chiaro/scuro, contrasto, saturazione, temperatura colore e correzione dei singoli canali **RGB** (così le dominanti si correggono senza dipendere dal driver della stampante), più il tasto **Inverti colori** (negativo) valido anche per il bianco e nero; tutto in anteprima, nella stampa e nel PDF, e un pulsante rimette tutto a zero
- **Preferenze e driver della stampante**: apre le impostazioni del driver per modifiche avanzate
- **Formato foto**: adatta alla pagina, oppure 10×15 cm o 13×18 cm stampate in proporzione (se il foglio è più piccolo la foto si riduce senza deformarsi)
- **Menu destro in Esplora risorse**: seleziona una o più foto → "Stampa con Visualizzatore Immagini CP" apre le foto nelle schede e la finestra di stampa
- **Stampa tutto**: tutta la cartella o le immagini di tutte le schede
- Zoom con rotella, trascinamento, doppio clic (100% / adatta), rotazione con R
- Formati: JPG, PNG, GIF, BMP, ICO, TIFF, WebP, TGA, DDS, HDR, EXR, PNM, QOI, SVG
- **Foto RAW** (CR2, CR3, NEF, ARW, DNG, ORF, RW2, RAF, PEF, SRW…): si mostra la JPEG di anteprima incorporata, quindi l'apertura è istantanea
- JPEG XL: supportato (decoder Rust integrato, nessuna DLL)
- HEIC / AVIF: decodificati con i codec di Windows. Serve l'estensione gratuita "Estensioni immagine HEIF" e/o "Estensioni immagine AVIF" da Microsoft Store
- Menu **File > Info**: "Lettore immagini opensource creato da Peppe CP in collaborazione con IA"

## Velocità

- Decodifica su più thread: l'interfaccia non si blocca mai
- Per le foto grandi si mostra subito un'anteprima, poi arriva la versione completa
- Si caricano in anticipo l'immagine precedente e le successive
- Se scorri velocemente, le immagini saltate vengono scartate dalla coda
- Disegno accelerato dalla GPU (OpenGL), nessuna DLL da installare

## Scorciatoie

| Tasto | Azione |
|---|---|
| ← → / Spazio / Backspace | precedente / successiva |
| Home / End | prima / ultima |
| 0 / 1 | adatta alla finestra / 100% |
| R / Maiusc+R | ruota a destra / sinistra |
| Ctrl+O / Ctrl+W | apri / chiudi scheda |
| Ctrl+P / Ctrl+Maiusc+P | stampa / stampa tutto |
| F11 | schermo intero |

## Compilare

Su Windows, con [Rust](https://rustup.rs) e [NSIS](https://nsis.sourceforge.io):

```
build-windows.bat
```

Crea nella cartella `dist`: l'installer e l'exe portatile.
Senza Windows: carica il progetto su GitHub, il workflow `.github/workflows/build.yml` compila tutto da solo.

Per rigenerare l'icona: `python tools/make_icon.py`.

## Licenza

MIT


## Novità 3.8.2

- Finestra di stampa più compatta: colori/margini, dimensione foto, regolazione foto e posizionamento manuale stanno in «Avanzate» a tendina, chiusa di default; niente spazio vuoto sotto.

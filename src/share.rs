//! Copia immagine e condivisione di sistema (menu File).
//!
//! - Copia immagine: pixel veri negli appunti (arboard), con rotazione e ritaglio correnti.
//! - Condividi: finestra di condivisione di Windows / pannello di macOS dove esistono;
//!   su Linux (nessuno standard unico) copia il file negli appunti come file, così si
//!   incolla in chat, posta e gestori file. Il messaggio all'utente dice sempre cosa è successo.

use std::borrow::Cow;
use std::path::Path;

/// Esito di "Condividi": cosa è successo davvero, da dire all'utente.
pub enum Shared {
    /// Finestra/pannello di condivisione del sistema mostrato.
    System,
    /// Nessuna condivisione di sistema: il file è stato copiato negli appunti come file.
    FileCopied,
}

/// Copia l'immagine corrente negli appunti come immagine vera (non il percorso).
/// `clipboard` resta vivo nell'app: su Linux gli appunti sono ospitati da chi li ha riempiti,
/// quindi chiuderlo subito farebbe sparire il contenuto.
pub fn copy_image(
    clipboard: &mut Option<arboard::Clipboard>,
    path: &Path,
    rot: u8,
    crop: Option<[f32; 4]>,
) -> Result<(), String> {
    let img = crate::print::load_for_print(path, rot, crop, u32::MAX)?;
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width() as usize, rgba.height() as usize);
    let data = arboard::ImageData { width: w, height: h, bytes: Cow::Owned(rgba.into_raw()) };
    clipboard_mut(clipboard)?.set_image(data).map_err(|e| e.to_string())
}

/// Copia il file negli appunti come file (incollabile in chat, posta, gestori file).
pub fn copy_file(clipboard: &mut Option<arboard::Clipboard>, path: &Path) -> Result<(), String> {
    let paths = [path.to_path_buf()];
    clipboard_mut(clipboard)?.set().file_list(&paths).map_err(|e| e.to_string())
}

fn clipboard_mut(clipboard: &mut Option<arboard::Clipboard>) -> Result<&mut arboard::Clipboard, String> {
    if clipboard.is_none() {
        *clipboard = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
    }
    Ok(clipboard.as_mut().expect("appunti appena creati"))
}

/// Condivide il file: condivisione di sistema su Windows e macOS; altrove copia il file
/// negli appunti e lo dichiara nell'esito.
pub fn share_file(clipboard: &mut Option<arboard::Clipboard>, path: &Path) -> Result<Shared, String> {
    #[cfg(all(windows, feature = "wic"))]
    {
        match windows_share::share(path) {
            Ok(()) => return Ok(Shared::System),
            Err(_) => {
                // la finestra di condivisione non si è aperta: si ripiega sul file copiato
                copy_file(clipboard, path)?;
                return Ok(Shared::FileCopied);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        match macos_share::share(path) {
            Ok(()) => return Ok(Shared::System),
            Err(_) => {
                copy_file(clipboard, path)?;
                return Ok(Shared::FileCopied);
            }
        }
    }
    #[cfg(not(any(all(windows, feature = "wic"), target_os = "macos")))]
    {
        copy_file(clipboard, path)?;
        Ok(Shared::FileCopied)
    }
}

/// Finestra di condivisione di Windows (WinRT DataTransferManager per la finestra attiva).
#[cfg(all(windows, feature = "wic"))]
mod windows_share {
    use std::cell::RefCell;
    use std::path::Path;

    use windows::ApplicationModel::DataTransfer::{DataRequestedEventArgs, DataTransferManager};
    use windows::Foundation::Collections::{IIterable, IIterable_Impl, IIterator, IIterator_Impl};
    use windows::Foundation::TypedEventHandler;
    use windows::Storage::{IStorageItem, StorageFile};
    use windows::Win32::UI::Shell::IDataTransferManagerInterop;
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    use windows::core::{factory, implement, ComObject, Interface, RuntimeType, IUnknownImpl, HSTRING};

    thread_local! {
        /// Gestore e registrazione correnti: il DataTransferManager è della finestra,
        /// registrare un gestore a ogni condivisione li accumulerebbe.
        static CURRENT: RefCell<Option<(DataTransferManager, windows::Foundation::EventRegistrationToken)>> = const { RefCell::new(None) };
    }


    #[implement(IIterable<T>)]
    struct StockIterable<T> where T: RuntimeType + 'static, T::Default: Clone { values: Vec<T::Default> }
    impl<T> IIterable_Impl<T> for StockIterable_Impl<T> where T: RuntimeType, T::Default: Clone {
        fn First(&self) -> windows::core::Result<IIterator<T>> {
            Ok(ComObject::new(StockIterator { owner: self.to_object(), current: 0.into() }).into_interface())
        }
    }
    #[implement(IIterator<T>)]
    struct StockIterator<T> where T: RuntimeType + 'static, T::Default: Clone {
        owner: ComObject<StockIterable<T>>, current: std::sync::atomic::AtomicUsize,
    }
    impl<T> IIterator_Impl<T> for StockIterator_Impl<T> where T: RuntimeType, T::Default: Clone {
        fn Current(&self) -> windows::core::Result<T> {
            let owner: &StockIterable<T> = &self.owner;
            let current = self.current.load(std::sync::atomic::Ordering::Relaxed);
            if owner.values.len() > current { T::from_default(&owner.values[current]) }
            else { Err(windows::core::Error::from(windows::core::imp::E_BOUNDS)) }
        }
        fn HasCurrent(&self) -> windows::core::Result<bool> {
            Ok(self.owner.values.len() > self.current.load(std::sync::atomic::Ordering::Relaxed))
        }
        fn MoveNext(&self) -> windows::core::Result<bool> {
            let current = self.current.load(std::sync::atomic::Ordering::Relaxed);
            if current < self.owner.values.len() { self.current.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
            Ok(self.owner.values.len() > current + 1)
        }
        fn GetMany(&self, values: &mut [T::Default]) -> windows::core::Result<u32> {
            let current = self.current.load(std::sync::atomic::Ordering::Relaxed);
            let actual = std::cmp::min(self.owner.values.len().saturating_sub(current), values.len());
            values[..actual].clone_from_slice(&self.owner.values[current..current + actual]);
            self.current.fetch_add(actual, std::sync::atomic::Ordering::Relaxed);
            Ok(actual as u32)
        }
    }
    fn iterable<T>(values: Vec<T::Default>) -> IIterable<T> where T: RuntimeType, T::Default: Clone {
        ComObject::new(StockIterable { values }).into_interface()
    }

    pub fn share(path: &Path) -> Result<(), String> {
        let path = path.to_path_buf();
        let title = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Immagine".to_string());
        let run = || -> windows::core::Result<()> {
            let hwnd = unsafe { GetForegroundWindow() };
            let interop: IDataTransferManagerInterop = factory::<DataTransferManager, IDataTransferManagerInterop>()?;
            let manager: DataTransferManager = unsafe { interop.GetForWindow(hwnd)? };
            // toglie il gestore della condivisione precedente, se c'è
            CURRENT.with(|cur| {
                if let Some((old_manager, token)) = cur.borrow_mut().take() {
                    let _ = old_manager.RemoveDataRequested(token);
                }
            });
            let handler = TypedEventHandler::<DataTransferManager, DataRequestedEventArgs>::new(move |_, args| {
                let Some(args) = args.as_ref() else { return Ok(()) };
                let request = args.Request()?;
                let data = request.Data()?;
                data.Properties()?.SetTitle(&HSTRING::from(title.as_str()))?;
                let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_path()))?.get()?;
                let item: IStorageItem = file.cast()?;
                data.SetStorageItems(&iterable(vec![Some(item)]), true)?;
                Ok(())
            });
            let token = manager.DataRequested(&handler)?;
            CURRENT.with(|cur| *cur.borrow_mut() = Some((manager, token)));
            unsafe { interop.ShowShareUIForWindow(hwnd) }
        };
        run().map_err(|e| e.to_string())
    }
}

/// Pannello di condivisione di macOS (NSSharingServicePicker) ancorato alla finestra attiva.
#[cfg(target_os = "macos")]
mod macos_share {
    use std::cell::RefCell;
    use std::path::Path;

    use objc2::rc::Retained;
    use objc2::{AllocAnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSSharingServicePicker};
    use objc2_foundation::{NSArray, NSPoint, NSRect, NSRectEdge, NSSize, NSString, NSURL};

    thread_local! {
        /// Il pannello mostrato: AppKit non lo tiene vivo da solo mentre è aperto.
        static SHOWN: RefCell<Option<Retained<NSSharingServicePicker>>> = const { RefCell::new(None) };
    }

    pub fn share(path: &Path) -> Result<(), String> {
        let mtm = MainThreadMarker::new().ok_or_else(|| "non sul thread principale".to_string())?;
        let app = NSApplication::sharedApplication(mtm);
        let window = app.keyWindow().or_else(|| app.mainWindow()).ok_or_else(|| "nessuna finestra attiva".to_string())?;
        let view = window.contentView().ok_or_else(|| "finestra senza contenuto".to_string())?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let items = NSArray::from_retained_slice(&[Retained::into_super(Retained::into_super(url))]);
        // SAFETY: gli elementi sono URL di file, come richiede il pannello.
        let picker = unsafe { NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &items) };
        let bounds = view.bounds();
        let rect = NSRect {
            origin: NSPoint { x: bounds.size.width / 2.0, y: bounds.size.height / 2.0 },
            size: NSSize { width: 1.0, height: 1.0 },
        };
        picker.showRelativeToRect_ofView_preferredEdge(rect, &view, NSRectEdge::MinY);
        SHOWN.with(|shown| *shown.borrow_mut() = Some(picker));
        Ok(())
    }
}

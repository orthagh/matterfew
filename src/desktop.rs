//! Intégration au bureau Windows, sur le modèle du client de bureau officiel :
//! - notifications avec l'identité de l'application (nom, icône) et clic qui
//!   ouvre le bon canal ;
//! - pastille sur l'icône de la barre des tâches (mentions, non-lus) ;
//! - icône dans la zone de notification, avec un menu, et fermeture de la
//!   fenêtre qui la réduit dans cette zone ;
//! - clignotement de la barre des tâches à l'arrivée d'une notification.
//!
//! Linux (GNOME, KDE) et macOS : notifications cliquables (`notify-rust`),
//! pastille du lanceur ou du Dock, icône StatusNotifierItem ou de la barre
//! des menus, une seule instance (socket Unix).

use std::sync::OnceLock;

/// Canal et équipe à ouvrir quand on clique sur une notification.
#[derive(Debug, Clone, Default)]
pub struct ClickTarget {
    /// Vide pour un message direct (pas d'équipe).
    pub team_id: String,
    pub channel_id: String,
    /// The message notified, and the root of its thread when it is a reply.
    pub post_id: String,
    pub root_id: String,
}

/// Action demandée depuis l'icône de la zone de notification.
#[derive(Debug, Clone, Copy)]
pub enum TrayAction {
    Show,
    Quit,
}

type Pipe<T> = (async_channel::Sender<T>, async_channel::Receiver<T>);

fn clicks_pipe() -> &'static Pipe<ClickTarget> {
    static PIPE: OnceLock<Pipe<ClickTarget>> = OnceLock::new();
    PIPE.get_or_init(async_channel::unbounded)
}

fn tray_pipe() -> &'static Pipe<TrayAction> {
    static PIPE: OnceLock<Pipe<TrayAction>> = OnceLock::new();
    PIPE.get_or_init(async_channel::unbounded)
}

/// Clics sur les notifications, à écouter depuis l'interface.
pub fn clicks() -> async_channel::Receiver<ClickTarget> {
    clicks_pipe().1.clone()
}

/// Actions de l'icône de la zone de notification.
pub fn tray_actions() -> async_channel::Receiver<TrayAction> {
    tray_pipe().1.clone()
}

/// Title of the main window. A development build says so, to be told apart
/// from an installed release running next to it.
fn main_window_title() -> String {
    let title = t!("app.window_title");
    if cfg!(debug_assertions) { format!("{title} (dev)") } else { title.to_string() }
}

#[cfg(windows)]
pub use windows_impl::*;

#[cfg(not(windows))]
pub use unix_impl::*;

#[cfg(windows)]
mod windows_impl {
    use super::{ClickTarget, clicks_pipe};
    use crate::icons;
    use anyhow::{Context as _, Result};
    use windows::Win32::Foundation::{HWND, TRUE};
    use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::Win32::UI::Shell::{ITaskbarList3, SetCurrentProcessExplicitAppUserModelID, TaskbarList};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconIndirect, DestroyIcon, FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx, HICON, ICONINFO,
        SW_HIDE, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    use windows::core::{HSTRING, PCWSTR};

    /// Identifiant de l'application pour Windows (notifications, barre des tâches).
    pub const AUMID: &str = "Matterfew.Client";
    use super::DISPLAY_NAME;

    /// Fermer la fenêtre la masque dans la zone de notification.
    pub const CLOSE_TO_TRAY: bool = true;

    /// Identity of the demo (`--demo`): its own taskbar group, so a pin made
    /// from its window never launches the demo in place of the application.
    const DEMO_AUMID: &str = "Matterfew.Demo";

    /// À appeler au démarrage : identité de l'application auprès de Windows.
    /// Windows n'affiche les notifications d'une application non installée
    /// que si un raccourci du menu Démarrer porte son identifiant : on crée
    /// (ou met à jour) ce raccourci, et on déclare nom et icône dans le
    /// registre utilisateur. Aucun droit administrateur n'est nécessaire.
    ///
    /// The shortcut is what a taskbar pin of the window launches. The demo
    /// never writes it, and a development build only when there is none, so
    /// that it keeps pointing at the installed application.
    pub fn init(demo: bool) {
        unsafe {
            let _ = SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(if demo { DEMO_AUMID } else { AUMID }));
        }
        if demo {
            return;
        }
        if let Err(err) = register_identity() {
            eprintln!("identité Windows non enregistrée : {err:#}");
        }
        if let Err(err) = start_menu_shortcut() {
            eprintln!("raccourci du menu Démarrer non créé : {err:#}");
        }
    }

    /// Raccourci « Matterfew » du menu Démarrer, portant l'identifiant.
    fn start_menu_shortcut() -> Result<()> {
        use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
        use windows::Win32::System::Com::IPersistFile;
        use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
        use windows::Win32::System::Variant::VT_LPWSTR;
        use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
        use windows::core::Interface;

        let exe = std::env::current_exe()?;
        let programs =
            dirs::data_dir().context("dossier AppData introuvable")?.join(r"Microsoft\Windows\Start Menu\Programs");
        let lnk = programs.join(format!("{DISPLAY_NAME}.lnk"));
        if cfg!(debug_assertions) && lnk.exists() {
            return Ok(());
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(exe.as_os_str()))?;
            if let Some(dir) = exe.parent() {
                link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
            }
            link.SetDescription(&HSTRING::from(DISPLAY_NAME))?;

            // Valeur texte (VT_LPWSTR) allouée par COM, libérée par PropVariantClear.
            let wide: Vec<u16> = AUMID.encode_utf16().chain(std::iter::once(0)).collect();
            let buffer = windows::Win32::System::Com::CoTaskMemAlloc(wide.len() * 2) as *mut u16;
            anyhow::ensure!(!buffer.is_null(), "mémoire insuffisante");
            std::ptr::copy_nonoverlapping(wide.as_ptr(), buffer, wide.len());
            let mut value = PROPVARIANT::default();
            (*value.Anonymous.Anonymous).vt = VT_LPWSTR;
            (*value.Anonymous.Anonymous).Anonymous.pwszVal = windows::core::PWSTR(buffer);

            let store: IPropertyStore = link.cast()?;
            let result = store.SetValue(&PKEY_AppUserModel_ID, &value).and_then(|_| store.Commit());
            let _ = PropVariantClear(&mut value);
            result?;

            let file: IPersistFile = link.cast()?;
            file.Save(&HSTRING::from(lnk.as_os_str()), true)?;
        }
        Ok(())
    }

    fn register_identity() -> Result<()> {
        let dir = dirs::data_local_dir().context("dossier local introuvable")?.join("matterfew");
        std::fs::create_dir_all(&dir)?;
        let icon = dir.join("icon.png");
        image::save_buffer(&icon, &icons::app_icon(256), 256, 256, image::ExtendedColorType::Rgba8)?;
        let key = windows_registry::CURRENT_USER.create(format!(r"Software\Classes\AppUserModelId\{AUMID}"))?;
        key.set_string("DisplayName", DISPLAY_NAME)?;
        key.set_string("IconUri", icon.to_string_lossy().as_ref())?;
        key.set_string("IconBackgroundColor", "FF1C58D9")?;
        Ok(())
    }

    /// Notification Windows ; un clic envoie `target` à l'interface. Muette :
    /// le son choisi dans les paramètres est joué par l'application.
    ///
    /// Les notifications affichées restent référencées ici : si l'objet était
    /// libéré, Windows ne pourrait plus nous prévenir du clic. Une seule
    /// notification par canal (étiquette = canal), comme le client officiel.
    pub fn show_notification(title: &str, body: &str, target: Option<ClickTarget>) -> Result<()> {
        use std::sync::Mutex;
        use windows::Data::Xml::Dom::XmlDocument;
        use windows::Foundation::TypedEventHandler;
        use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

        static LIVE: Mutex<Vec<ToastNotification>> = Mutex::new(Vec::new());

        let xml = XmlDocument::new()?;
        xml.LoadXml(&HSTRING::from(format!(
            r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual><audio silent="true"/></toast>"#,
            xml_escape(title),
            xml_escape(body)
        )))?;
        let toast = ToastNotification::CreateToastNotification(&xml)?;
        if let Some(target) = &target {
            toast.SetTag(&HSTRING::from(&target.channel_id))?;
            toast.SetGroup(&HSTRING::from("matterfew"))?;
        }
        let sender = clicks_pipe().0.clone();
        toast.Activated(&TypedEventHandler::new(move |_, _| {
            if let Some(target) = &target {
                let _ = sender.send_blocking(target.clone());
            }
            Ok(())
        }))?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?.Show(&toast)?;

        let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        live.push(toast);
        if live.len() > 30 {
            live.remove(0);
        }
        Ok(())
    }

    fn xml_escape(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }

    /// Titre de la fenêtre principale (sert à retrouver l'instance déjà lancée).
    pub fn window_title() -> String {
        super::main_window_title()
    }

    /// Une seule instance : si l'application tourne déjà (éventuellement
    /// réduite dans la zone de notification), on ramène sa fenêtre au premier
    /// plan et on renvoie `false` pour que celle-ci s'arrête.
    pub fn single_instance() -> bool {
        use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
        use windows::Win32::System::Threading::CreateMutexW;
        use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
        unsafe {
            // Le verrou vit jusqu'à la fin du processus (jamais refermé).
            let Ok(_mutex) = CreateMutexW(None, true, &HSTRING::from(format!(r"Local\{AUMID}.instance"))) else {
                return true;
            };
            if GetLastError() != ERROR_ALREADY_EXISTS {
                return true;
            }
            if let Ok(hwnd) = FindWindowW(PCWSTR::null(), &HSTRING::from(window_title())) {
                show_window(hwnd.0 as isize);
            }
            false
        }
    }

    /// Poignée Win32 de la fenêtre GPUI.
    pub fn hwnd(window: &gpui_kit::Window) -> Option<isize> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            _ => None,
        }
    }

    fn to_hwnd(h: isize) -> HWND {
        HWND(h as *mut core::ffi::c_void)
    }

    /// Fait clignoter le bouton de la barre des tâches jusqu'au retour sur la fenêtre.
    pub fn flash(hwnd: isize) {
        let info = FLASHWINFO {
            cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
            hwnd: to_hwnd(hwnd),
            dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
            uCount: 3,
            dwTimeout: 0,
        };
        unsafe {
            let _ = FlashWindowEx(&info);
        }
    }

    /// The window is active again. Nothing to do here: `FLASHW_TIMERNOFG`
    /// already stops the flashing when the window comes to the foreground.
    pub fn attention_seen(_hwnd: isize) {}

    /// The channel was read. Nothing to take back here: toasts leave on their own.
    pub fn close_notifications(_channel_id: &str) {}

    pub fn hide_window(hwnd: isize) {
        unsafe {
            let _ = ShowWindow(to_hwnd(hwnd), SW_HIDE);
        }
    }

    pub fn show_window(hwnd: isize) {
        unsafe {
            let _ = ShowWindow(to_hwnd(hwnd), SW_RESTORE);
            let _ = SetForegroundWindow(to_hwnd(hwnd));
        }
    }

    /// Icône Windows à partir de pixels RGBA.
    unsafe fn hicon_from_rgba(rgba: &[u8], size: i32) -> Result<HICON> {
        let bgra: Vec<u8> = rgba.chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
        let mask_bits = vec![0u8; (size * size / 8) as usize];
        unsafe {
            let color = CreateBitmap(size, size, 1, 32, Some(bgra.as_ptr().cast()));
            let mask = CreateBitmap(size, size, 1, 1, Some(mask_bits.as_ptr().cast()));
            let info = ICONINFO { fIcon: TRUE, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
            let icon = CreateIconIndirect(&info);
            let _ = DeleteObject(color.into());
            let _ = DeleteObject(mask.into());
            Ok(icon?)
        }
    }

    /// Colours the native title bar like the window's content (Windows 11;
    /// Windows 10 only takes the light or dark variant). `bg` and `fg` are
    /// sRGB bytes.
    pub fn set_title_bar(hwnd: isize, bg: [u8; 3], fg: [u8; 3], dark: bool) {
        use windows::Win32::Foundation::COLORREF;
        use windows::Win32::Graphics::Dwm::{
            DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
        };
        use windows::core::BOOL;
        let colorref = |[r, g, b]: [u8; 3]| COLORREF(u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16);
        let hwnd = to_hwnd(hwnd);
        unsafe {
            let dark = BOOL::from(dark);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark as *const _ as _,
                size_of::<BOOL>() as u32,
            );
            for (attribute, color) in [(DWMWA_CAPTION_COLOR, colorref(bg)), (DWMWA_TEXT_COLOR, colorref(fg))] {
                let _ = DwmSetWindowAttribute(hwnd, attribute, &color as *const _ as _, size_of::<COLORREF>() as u32);
            }
        }
    }

    /// Pastille de la barre des tâches (rien si tout est lu).
    /// À appeler depuis le thread de l'interface.
    pub fn set_taskbar_badge(hwnd: isize, mentions: i64, unread: bool, expired: bool) {
        thread_local! {
            static TASKBAR: Option<ITaskbarList3> = unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)
                    .ok()
                    .filter(|t: &ITaskbarList3| t.HrInit().is_ok())
            };
        }
        TASKBAR.with(|taskbar| {
            let Some(taskbar) = taskbar else { return };
            unsafe {
                match icons::overlay_badge(16, mentions, unread, expired) {
                    Some(px) => {
                        let Ok(icon) = hicon_from_rgba(&px, 16) else { return };
                        let label = if expired {
                            t!("tray.session_expired").to_string()
                        } else if mentions > 0 {
                            if mentions == 1 {
                                t!("tray.mentions.one").to_string()
                            } else {
                                t!("tray.mentions.other", count = mentions).to_string()
                            }
                        } else {
                            t!("tray.unread").to_string()
                        };
                        let _ = taskbar.SetOverlayIcon(to_hwnd(hwnd), icon, &HSTRING::from(label));
                        let _ = DestroyIcon(icon);
                    }
                    None => {
                        let _ = taskbar.SetOverlayIcon(to_hwnd(hwnd), HICON::default(), PCWSTR::null());
                    }
                }
            }
        });
    }

    pub use super::sys_tray::Tray;
}

/// Icône de la zone de notification (Windows) ou de la barre des menus
/// (macOS), avec la bibliothèque `tray-icon`.
#[cfg(any(windows, target_os = "macos"))]
mod sys_tray {
    use super::{DISPLAY_NAME, TrayAction, tray_pipe};
    use crate::icons;

    /// Icône de la zone de notification. À créer sur le thread principal.
    pub struct Tray {
        icon: tray_icon::TrayIcon,
        state: (i64, bool),
    }

    impl Tray {
        pub fn new() -> Option<Self> {
            use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
            use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

            // macOS : AppKit n'accepte l'icône que depuis le fil principal (les
            // tests de bout en bout construisent l'interface sur un autre fil).
            #[cfg(target_os = "macos")]
            objc2::MainThreadMarker::new()?;

            let menu = Menu::new();
            let open = MenuItem::with_id("open", t!("tray.open"), true, None);
            let quit = MenuItem::with_id("quit", t!("tray.quit"), true, None);
            menu.append_items(&[&open, &PredefinedMenuItem::separator(), &quit]).ok()?;

            let icon = tray_icon::Icon::from_rgba(icons::tray_icon(32, 0, false), 32, 32).ok()?;
            let tray = TrayIconBuilder::new()
                .with_icon(icon)
                .with_tooltip(DISPLAY_NAME)
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .build()
                .ok()?;

            let sender = tray_pipe().0.clone();
            TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
                let left_up = matches!(
                    event,
                    TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
                        | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }
                );
                if left_up {
                    let _ = sender.send_blocking(TrayAction::Show);
                }
            }));
            let sender = tray_pipe().0.clone();
            MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
                let action = match event.id.0.as_str() {
                    "open" => TrayAction::Show,
                    "quit" => TrayAction::Quit,
                    _ => return,
                };
                let _ = sender.send_blocking(action);
            }));
            Some(Self { icon: tray, state: (0, false) })
        }

        /// Met à jour l'icône et l'infobulle selon les mentions et non-lus.
        pub fn update(&mut self, mentions: i64, unread: bool) {
            if self.state == (mentions, unread) {
                return;
            }
            self.state = (mentions, unread);
            if let Ok(icon) = tray_icon::Icon::from_rgba(icons::tray_icon(32, mentions, unread), 32, 32) {
                let _ = self.icon.set_icon(Some(icon));
            }
            let tooltip = match (mentions, unread) {
                (0, false) => DISPLAY_NAME.to_string(),
                (0, true) => format!("{DISPLAY_NAME} — {}", t!("tray.unread_lower")),
                (1, _) => format!("{DISPLAY_NAME} — {}", t!("tray.mentions.one")),
                (n, _) => format!("{DISPLAY_NAME} — {}", t!("tray.mentions.other", count = n)),
            };
            let _ = self.icon.set_tooltip(Some(tooltip));
        }
    }
}

/// Nom affiché de l'application (raccourcis, infobulles).
const DISPLAY_NAME: &str = "Matterfew";

/// Linux (GNOME, KDE…) et macOS.
#[cfg(not(windows))]
mod unix_impl {
    #[cfg(not(target_os = "linux"))]
    use super::clicks_pipe;
    use super::{ClickTarget, TrayAction, tray_pipe};

    /// Pas de fermeture vers la zone de notification hors Windows : fermer la
    /// fenêtre quitte l'application, comme la plupart des applications GNOME.
    pub const CLOSE_TO_TRAY: bool = false;

    pub fn window_title() -> String {
        super::main_window_title()
    }

    /// Identifiant de l'application (bundle macOS, nom D-Bus, Flatpak).
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    const APP_ID: &str = "io.github.orthagh.Matterfew";

    pub fn init(_demo: bool) {
        // macOS : les notifications portent le nom et l'icône de l'application.
        #[cfg(target_os = "macos")]
        let _ = notify_rust::set_application(APP_ID);
    }

    /// Une seule instance : une prise locale (socket Unix) dans le dossier
    /// d'exécution de l'utilisateur. Si une instance répond, on lui demande
    /// de revenir au premier plan, et on s'arrête.
    pub fn single_instance() -> bool {
        use std::io::{Read as _, Write as _};
        use std::os::unix::net::{UnixListener, UnixStream};

        let dir = dirs::runtime_dir().or_else(dirs::cache_dir).unwrap_or_else(std::env::temp_dir);
        let path = dir.join("matterfew.sock");
        if let Ok(mut stream) = UnixStream::connect(&path) {
            let _ = stream.write_all(b"show");
            return false;
        }
        // Prise orpheline (instance arrêtée brutalement) : on la remplace.
        let _ = std::fs::remove_file(&path);
        let Ok(listener) = UnixListener::bind(&path) else { return true };
        let sender = tray_pipe().0.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buf = [0u8; 8];
                let _ = stream.read(&mut buf);
                let _ = sender.send_blocking(TrayAction::Show);
            }
        });
        true
    }

    /// Notification du bureau ; un clic ouvre le canal (actions XDG sous
    /// Linux, Centre de notifications sous macOS).
    #[cfg(target_os = "linux")]
    pub fn show_notification(title: &str, body: &str, target: Option<ClickTarget>) -> anyhow::Result<()> {
        linux::notify(title, body, target)
    }

    #[cfg(target_os = "linux")]
    pub use linux::{activate_with_token, copy_image, serve_clipboard};

    #[cfg(not(target_os = "linux"))]
    pub fn show_notification(title: &str, body: &str, target: Option<ClickTarget>) -> anyhow::Result<()> {
        let mut notification = notify_rust::Notification::new();
        notification.summary(title).body(body).appname(super::DISPLAY_NAME);
        let handle = notification.show()?;
        if let Some(target) = target {
            let sender = clicks_pipe().0.clone();
            std::thread::spawn(move || {
                handle.wait_for_action(|action| {
                    if action == "default" {
                        let _ = sender.send_blocking(target);
                    }
                });
            });
        }
        Ok(())
    }

    /// Pas de poignée de fenêtre ici : une valeur fixe, pour que l'interface
    /// mette à jour la pastille et signale les mentions comme sous Windows.
    pub fn hwnd(_window: &gpui_kit::Window) -> Option<isize> {
        Some(0)
    }

    /// Une mention arrive alors que la fenêtre n'a pas le focus.
    pub fn flash(_hwnd: isize) {
        #[cfg(target_os = "linux")]
        linux::urgent();
        #[cfg(target_os = "macos")]
        macos::bounce();
    }

    /// The window is active again: the launcher stops asking for attention.
    pub fn attention_seen(_hwnd: isize) {
        #[cfg(target_os = "linux")]
        linux::calm();
    }

    /// The channel was read: its notifications leave the desktop's list.
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    pub fn close_notifications(channel_id: &str) {
        #[cfg(target_os = "linux")]
        linux::close_notifications(channel_id);
    }

    pub fn hide_window(_hwnd: isize) {}
    pub fn show_window(_hwnd: isize) {}
    pub fn set_title_bar(_hwnd: isize, _bg: [u8; 3], _fg: [u8; 3], _dark: bool) {}

    /// Pastille de l'icône du lanceur (Linux) ou du Dock (macOS).
    pub fn set_taskbar_badge(_hwnd: isize, mentions: i64, unread: bool, expired: bool) {
        #[cfg(target_os = "linux")]
        linux::badge(mentions, unread, expired);
        #[cfg(target_os = "macos")]
        macos::badge(mentions, unread, expired);
    }

    #[cfg(target_os = "macos")]
    pub use super::sys_tray::Tray;
    #[cfg(target_os = "linux")]
    pub use linux::Tray;

    /// Linux : pastille du lanceur (« LauncherEntry », compris par KDE Plasma,
    /// le dock d'Ubuntu et Dash to Dock) et icône StatusNotifierItem (KDE ;
    /// GNOME avec l'extension AppIndicator, installée d'office sur Ubuntu).
    #[cfg(target_os = "linux")]
    mod linux {
        use super::super::{TrayAction, tray_pipe};
        use crate::icons;
        use std::collections::HashMap;
        use std::sync::{Mutex, OnceLock};
        use std::time::{Duration, Instant};

        use futures::StreamExt as _;
        use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

        use super::super::{ClickTarget, clicks_pipe};

        /// Fichier `.desktop` de l'application, selon l'emballage.
        pub fn desktop_entry() -> String {
            if let Ok(id) = std::env::var("FLATPAK_ID") {
                return id;
            }
            if let Ok(name) = std::env::var("SNAP_NAME") {
                return format!("{name}_matterfew");
            }
            "matterfew".to_string()
        }

        /// What the session bus thread is asked to do.
        enum Update {
            /// Launcher entry: the mention count. The launcher merges the
            /// properties it receives, so an update only carries what it changes.
            Count(i64),
            /// Launcher entry: the urgency flag.
            Urgent(bool),
            Notify {
                title: String,
                body: String,
                target: Option<ClickTarget>,
            },
            /// The channel was read: its notifications leave the desktop's list.
            Close(String),
        }

        /// The activation token of the last notification click, and when it came.
        fn activation_token() -> &'static Mutex<Option<(String, Instant)>> {
            static TOKEN: Mutex<Option<(String, Instant)>> = Mutex::new(None);
            &TOKEN
        }

        /// Brings the window forward after a notification click, on Wayland.
        ///
        /// A Wayland compositor only gives focus to a window that shows a token
        /// tied to a user action. GPUI asks for one of its own, which is refused
        /// when the click happened in the desktop's notification: the window
        /// stays behind. The desktop sends a valid token with the click, so it
        /// is handed to the compositor here, over GPUI's own connection.
        ///
        /// Returns false when there is no fresh token or no Wayland window, and
        /// GPUI's activation is all there is.
        pub fn activate_with_token(window: &gpui_kit::Window) -> bool {
            use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};

            let token = activation_token().lock().unwrap_or_else(|e| e.into_inner()).take();
            let Some((token, at)) = token else { return false };
            if at.elapsed() > Duration::from_secs(10) {
                return false;
            }
            // GPUI's own `window_handle` is another thing: name the trait.
            let (Ok(display), Ok(surface)) =
                (HasDisplayHandle::display_handle(window), HasWindowHandle::window_handle(window))
            else {
                return false;
            };
            let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) =
                (display.as_raw(), surface.as_raw())
            else {
                return false;
            };
            // SAFETY: both pointers come from GPUI's live window on this, the
            // UI thread, where GPUI makes all its own Wayland calls.
            unsafe { wayland::activate(display.display.as_ptr(), surface.surface.as_ptr(), token) }.is_some()
        }

        /// Puts a PNG image on the clipboard, which GPUI only does for text
        /// on Linux. False where it cannot be done (an X11 session).
        pub fn copy_image(window: &gpui_kit::Window, png: Vec<u8>) -> bool {
            use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};

            let Ok(display) = HasDisplayHandle::display_handle(window) else { return false };
            let RawDisplayHandle::Wayland(display) = display.as_raw() else { return false };
            // SAFETY: the pointer comes from GPUI's live window on this, the UI
            // thread, where GPUI makes all its own Wayland calls.
            unsafe { wayland::copy_png(display.display.as_ptr(), png) }.is_some()
        }

        /// To call often while an image of ours is on the clipboard: other
        /// applications ask for it through a queue GPUI does not look at.
        /// False once the image is no longer offered.
        pub fn serve_clipboard() -> bool {
            wayland::pump()
        }

        mod wayland {
            use std::cell::RefCell;
            use std::ffi::c_void;
            use std::mem::ManuallyDrop;
            use std::sync::Arc;

            use wayland_client::backend::{Backend, ObjectId};
            use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
            use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
            use wayland_client::protocol::wl_data_device_manager::WlDataDeviceManager;
            use wayland_client::protocol::wl_data_offer::WlDataOffer;
            use wayland_client::protocol::wl_data_source::{self, WlDataSource};
            use wayland_client::protocol::wl_keyboard::{self, WlKeyboard};
            use wayland_client::protocol::wl_seat::WlSeat;
            use wayland_client::protocol::{wl_registry::WlRegistry, wl_surface::WlSurface};
            use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};
            use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

            /// What our own queue keeps between two looks at it.
            #[derive(Default)]
            struct State {
                /// Serial of the last keyboard event: a selection is set in
                /// answer to one.
                serial: u32,
                image: Option<Offered>,
            }

            /// An image on the clipboard: its bytes, the source that offers
            /// them, and the keyboard that gave the serial.
            struct Offered {
                png: Arc<Vec<u8>>,
                source: WlDataSource,
                keyboard: WlKeyboard,
            }

            impl State {
                fn forget_image(&mut self) {
                    if let Some(offered) = self.image.take() {
                        offered.source.destroy();
                        if offered.keyboard.version() >= 3 {
                            offered.keyboard.release();
                        }
                    }
                }
            }

            impl Dispatch<WlRegistry, GlobalListContents> for State {
                fn event(
                    _: &mut Self,
                    _: &WlRegistry,
                    _: <WlRegistry as Proxy>::Event,
                    _: &GlobalListContents,
                    _: &Connection,
                    _: &QueueHandle<Self>,
                ) {
                }
            }

            delegate_noop!(State: ignore XdgActivationV1);
            delegate_noop!(State: ignore WlSeat);
            delegate_noop!(State: ignore WlDataDeviceManager);
            delegate_noop!(State: ignore WlDataOffer);

            impl Dispatch<WlKeyboard, ()> for State {
                fn event(
                    state: &mut Self,
                    _: &WlKeyboard,
                    event: wl_keyboard::Event,
                    _: &(),
                    _: &Connection,
                    _: &QueueHandle<Self>,
                ) {
                    // A keymap comes with a file descriptor, closed as the
                    // event is dropped.
                    match event {
                        wl_keyboard::Event::Enter { serial, .. }
                        | wl_keyboard::Event::Key { serial, .. }
                        | wl_keyboard::Event::Modifiers { serial, .. } => state.serial = serial,
                        _ => {}
                    }
                }
            }

            impl Dispatch<WlDataDevice, ()> for State {
                fn event(
                    _: &mut Self,
                    _: &WlDataDevice,
                    _: wl_data_device::Event,
                    _: &(),
                    _: &Connection,
                    _: &QueueHandle<Self>,
                ) {
                }

                wayland_client::event_created_child!(State, WlDataDevice, [
                    wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
                ]);
            }

            impl Dispatch<WlDataSource, ()> for State {
                fn event(
                    state: &mut Self,
                    source: &WlDataSource,
                    event: wl_data_source::Event,
                    _: &(),
                    _: &Connection,
                    _: &QueueHandle<Self>,
                ) {
                    let ours = state.image.as_ref().is_some_and(|offered| &offered.source == source);
                    match event {
                        // Another application pastes. Written off this thread:
                        // the reader takes the bytes at its own pace.
                        wl_data_source::Event::Send { fd, .. } if ours => {
                            let png = state.image.as_ref().map(|offered| offered.png.clone());
                            std::thread::spawn(move || {
                                if let Some(png) = png {
                                    write_patiently(std::fs::File::from(fd), &png);
                                }
                            });
                        }
                        // Something else was copied since.
                        wl_data_source::Event::Cancelled if ours => state.forget_image(),
                        wl_data_source::Event::Cancelled => source.destroy(),
                        _ => {}
                    }
                }
            }

            /// Writes all of `bytes` to a pipe that may be non-blocking: the
            /// application that pastes often makes it so, and a plain
            /// `write_all` then stops at the first full pipe, 64 KiB in. Gives
            /// up when the reader has taken nothing for ten seconds.
            fn write_patiently(mut to: impl std::io::Write, bytes: &[u8]) -> bool {
                use std::io::ErrorKind;
                use std::time::{Duration, Instant};

                let mut rest = bytes;
                let mut last_progress = Instant::now();
                while !rest.is_empty() {
                    match to.write(rest) {
                        Ok(0) => return false,
                        Ok(written) => {
                            rest = &rest[written..];
                            last_progress = Instant::now();
                        }
                        Err(err) if err.kind() == ErrorKind::Interrupted => {}
                        Err(err) if err.kind() == ErrorKind::WouldBlock => {
                            if last_progress.elapsed() > Duration::from_secs(10) {
                                return false;
                            }
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        Err(_) => return false,
                    }
                }
                true
            }

            struct Handle {
                conn: Connection,
                queue: EventQueue<State>,
                globals: GlobalList,
                state: State,
                /// Bound once: neither can be given back.
                clipboard: Option<(WlSeat, WlDataDeviceManager)>,
            }

            thread_local! {
                /// Our own event queue on GPUI's display, made once (a registry
                /// cannot be destroyed) and never dropped: at exit GPUI may
                /// already have closed the display under it.
                static HANDLE: RefCell<Option<ManuallyDrop<Handle>>> = const { RefCell::new(None) };
            }

            /// # Safety
            /// `display` is the live `wl_display` of a window of this thread.
            unsafe fn with_handle<R>(display: *mut c_void, f: impl FnOnce(&mut Handle) -> Option<R>) -> Option<R> {
                HANDLE.with(|handle| {
                    let mut handle = handle.borrow_mut();
                    if handle.is_none() {
                        let backend = unsafe { Backend::from_foreign_display(display.cast()) };
                        let conn = Connection::from_backend(backend);
                        let (globals, queue) = registry_queue_init::<State>(&conn).ok()?;
                        *handle = Some(ManuallyDrop::new(Handle {
                            conn,
                            queue,
                            globals,
                            state: State::default(),
                            clipboard: None,
                        }));
                    }
                    let handle = &mut **handle.as_mut()?;
                    let _ = handle.queue.dispatch_pending(&mut handle.state);
                    f(handle)
                })
            }

            /// # Safety
            /// `display` and `surface` are the live `wl_display` and
            /// `wl_surface` of a window of this thread.
            pub unsafe fn activate(display: *mut c_void, surface: *mut c_void, token: String) -> Option<()> {
                unsafe {
                    with_handle(display, |handle| {
                        let activation: XdgActivationV1 =
                            handle.globals.bind(&handle.queue.handle(), 1..=1, ()).ok()?;
                        let id = ObjectId::from_ptr(WlSurface::interface(), surface.cast()).ok()?;
                        let surface = WlSurface::from_id(&handle.conn, id).ok()?;
                        activation.activate(token, &surface);
                        activation.destroy();
                        handle.conn.flush().ok()
                    })
                }
            }

            /// Offers a PNG image as the content of the clipboard.
            ///
            /// # Safety
            /// `display` is the live `wl_display` of a window of this thread.
            pub unsafe fn copy_png(display: *mut c_void, png: Vec<u8>) -> Option<()> {
                unsafe {
                    with_handle(display, |handle| {
                        let qh = handle.queue.handle();
                        handle.state.forget_image();
                        if handle.clipboard.is_none() {
                            let seat: WlSeat = handle.globals.bind(&qh, 1..=5, ()).ok()?;
                            let manager: WlDataDeviceManager = handle.globals.bind(&qh, 1..=3, ()).ok()?;
                            handle.clipboard = Some((seat, manager));
                        }
                        let (seat, manager) = handle.clipboard.clone()?;
                        // A keyboard of our own: the compositor tells it at once
                        // that the window has the focus, with the serial that a
                        // selection must quote.
                        let keyboard = seat.get_keyboard(&qh, ());
                        handle.queue.roundtrip(&mut handle.state).ok()?;
                        let source = manager.create_data_source(&qh, ());
                        source.offer("image/png".into());
                        // A data device only for the time to set the selection:
                        // the clipboard and the files dropped on the window must
                        // keep going to GPUI's own.
                        let device = manager.get_data_device(&seat, &qh, ());
                        device.set_selection(Some(&source), handle.state.serial);
                        if device.version() >= 2 {
                            device.release();
                        }
                        handle.state.image = Some(Offered { png: Arc::new(png), source, keyboard });
                        handle.conn.flush().ok()
                    })
                }
            }

            /// Handles what arrived on our queue: a request for the image, or
            /// its dismissal. False once no image is offered any more.
            pub fn pump() -> bool {
                HANDLE.with(|handle| {
                    let mut handle = handle.borrow_mut();
                    let Some(handle) = handle.as_mut() else { return false };
                    let handle = &mut **handle;
                    let _ = handle.queue.dispatch_pending(&mut handle.state);
                    let _ = handle.conn.flush();
                    handle.state.image.is_some()
                })
            }

            #[cfg(test)]
            mod tests {
                use std::io::Read as _;
                use std::os::unix::net::UnixStream;

                /// The pipe of a paste is often non-blocking and smaller than
                /// the image: every byte must still arrive.
                #[test]
                fn an_image_larger_than_the_pipe_is_written_whole() {
                    let (writer, mut reader) = UnixStream::pair().unwrap();
                    writer.set_nonblocking(true).unwrap();
                    let image: Vec<u8> = (0..1_500_000u32).map(|i| (i % 251) as u8).collect();
                    let expected = image.clone();
                    let reading = std::thread::spawn(move || {
                        let mut got = Vec::new();
                        let mut chunk = [0u8; 4096];
                        loop {
                            // A reader slower than the writer.
                            std::thread::sleep(std::time::Duration::from_micros(50));
                            match reader.read(&mut chunk) {
                                Ok(0) | Err(_) => break got,
                                Ok(n) => got.extend_from_slice(&chunk[..n]),
                            }
                        }
                    });
                    assert!(super::write_patiently(&writer, &image));
                    drop(writer);
                    assert!(reading.join().unwrap() == expected);
                }
            }
        }

        const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
        const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";

        /// The text of a notification as the desktop must be given it. Where
        /// the desktop reads markup there (`body-markup`: bold, links,
        /// pictures), what a message says must not be taken for some.
        fn body_text(body: &str, reads_markup: bool) -> String {
            if !reads_markup {
                return body.to_string();
            }
            body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        }

        pub fn notify(title: &str, body: &str, target: Option<ClickTarget>) -> anyhow::Result<()> {
            let tx = bus().as_ref().ok_or_else(|| anyhow::anyhow!("no session bus thread"))?;
            tx.send(Update::Notify { title: title.to_string(), body: body.to_string(), target })
                .map_err(|_| anyhow::anyhow!("no session bus connection"))
        }

        /// The dock also counts the notifications left in the desktop's list,
        /// so a channel that was read takes its own back.
        pub fn close_notifications(channel_id: &str) {
            if let Some(tx) = bus() {
                let _ = tx.send(Update::Close(channel_id.to_string()));
            }
        }

        /// The next signal of the notification service, forever pending once
        /// the stream is gone.
        async fn next_signal(signals: &mut Option<zbus::MessageStream>) -> zbus::Message {
            loop {
                match signals {
                    Some(stream) => match stream.next().await {
                        Some(Ok(message)) => return message,
                        Some(Err(_)) => {}
                        None => *signals = None,
                    },
                    None => std::future::pending::<()>().await,
                }
            }
        }

        /// Everything sent to the session bus leaves from one dedicated thread
        /// (its own tokio loop and connection), so the interface never waits.
        /// One connection matters: the desktop reports the clicks on a
        /// notification to the connection that sent it, and GNOME lets no
        /// other connection close it.
        fn bus() -> &'static Option<UnboundedSender<Update>> {
            static SENDER: OnceLock<Option<UnboundedSender<Update>>> = OnceLock::new();
            SENDER.get_or_init(|| {
                let (tx, mut rx) = unbounded_channel::<Update>();
                let uri = format!("application://{}.desktop", desktop_entry());
                std::thread::Builder::new()
                    .name("session-bus".into())
                    .spawn(move || {
                        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
                            return;
                        };
                        rt.block_on(async move {
                            let Ok(conn) = zbus::Connection::session().await else { return };
                            let rule = zbus::MatchRule::builder()
                                .msg_type(zbus::message::Type::Signal)
                                .interface(NOTIFICATIONS)
                                .map(|rule| rule.build());
                            let mut signals = match rule {
                                Ok(rule) => zbus::MessageStream::for_match_rule(rule, &conn, None).await.ok(),
                                Err(_) => None,
                            };
                            // Notifications still listed by the desktop.
                            let mut open: HashMap<u32, ClickTarget> = HashMap::new();
                            // Whether the desktop reads markup in the text of
                            // a notification: asked once, at the first one.
                            let mut reads_markup: Option<bool> = None;
                            loop {
                                let update = tokio::select! {
                                    update = rx.recv() => match update {
                                        Some(update) => update,
                                        None => break,
                                    },
                                    message = next_signal(&mut signals) => {
                                        let header = message.header();
                                        match header.member().map(|member| member.as_str()) {
                                            Some("ActionInvoked") => {
                                                if let Ok((id, action)) = message.body().deserialize::<(u32, String)>()
                                                    && action == "default"
                                                    && let Some(target) = open.get(&id)
                                                {
                                                    let _ = clicks_pipe().0.try_send(target.clone());
                                                }
                                            }
                                            // Sent right before the click itself.
                                            Some("ActivationToken") => {
                                                if let Ok((_id, token)) = message.body().deserialize::<(u32, String)>() {
                                                    let mut slot =
                                                        activation_token().lock().unwrap_or_else(|e| e.into_inner());
                                                    *slot = Some((token, Instant::now()));
                                                }
                                            }
                                            Some("NotificationClosed") => {
                                                if let Ok((id, _reason)) = message.body().deserialize::<(u32, u32)>() {
                                                    open.remove(&id);
                                                }
                                            }
                                            _ => {}
                                        }
                                        continue;
                                    }
                                };
                                let mut props: HashMap<&str, zbus::zvariant::Value> = HashMap::new();
                                match update {
                                    Update::Count(count) => {
                                        props.insert("count", count.into());
                                        props.insert("count-visible", (count > 0).into());
                                    }
                                    Update::Urgent(urgent) => {
                                        props.insert("urgent", urgent.into());
                                    }
                                    Update::Notify { title, body, target } => {
                                        if reads_markup.is_none() {
                                            let asked = conn
                                                .call_method(
                                                    Some(NOTIFICATIONS),
                                                    NOTIFICATIONS_PATH,
                                                    Some(NOTIFICATIONS),
                                                    "GetCapabilities",
                                                    &(),
                                                )
                                                .await;
                                            reads_markup = asked
                                                .ok()
                                                .and_then(|reply| reply.body().deserialize::<Vec<String>>().ok())
                                                .map(|can| can.iter().any(|one| one == "body-markup"));
                                        }
                                        // Unknown: taken as markup, the safe side.
                                        let body = body_text(&body, reads_markup.unwrap_or(true));
                                        let open_label = t!("tray.open").to_string();
                                        let mut hints: HashMap<&str, zbus::zvariant::Value> = HashMap::new();
                                        hints.insert("desktop-entry", desktop_entry().into());
                                        // The sound chosen in the settings is played by the app.
                                        hints.insert("suppress-sound", true.into());
                                        let reply = conn
                                            .call_method(
                                                Some(NOTIFICATIONS),
                                                NOTIFICATIONS_PATH,
                                                Some(NOTIFICATIONS),
                                                "Notify",
                                                &(
                                                    super::super::DISPLAY_NAME,
                                                    0u32,
                                                    "",
                                                    title.as_str(),
                                                    body.as_str(),
                                                    vec!["default", open_label.as_str()],
                                                    hints,
                                                    -1i32,
                                                ),
                                            )
                                            .await;
                                        if let (Ok(reply), Some(target)) = (reply, target)
                                            && let Ok(id) = reply.body().deserialize::<u32>()
                                        {
                                            open.insert(id, target);
                                        }
                                        continue;
                                    }
                                    Update::Close(channel_id) => {
                                        let ids: Vec<u32> = open
                                            .iter()
                                            .filter(|(_, target)| target.channel_id == channel_id)
                                            .map(|(id, _)| *id)
                                            .collect();
                                        for id in ids {
                                            open.remove(&id);
                                            let _ = conn
                                                .call_method(
                                                    Some(NOTIFICATIONS),
                                                    NOTIFICATIONS_PATH,
                                                    Some(NOTIFICATIONS),
                                                    "CloseNotification",
                                                    &id,
                                                )
                                                .await;
                                        }
                                        continue;
                                    }
                                }
                                let _ = conn
                                    .emit_signal(
                                        None::<&str>,
                                        "/io/github/orthagh/Matterfew",
                                        "com.canonical.Unity.LauncherEntry",
                                        "Update",
                                        &(uri.as_str(), props),
                                    )
                                    .await;
                            }
                        });
                    })
                    .ok()
                    .map(|_| tx)
            })
        }

        pub fn badge(mentions: i64, unread: bool, expired: bool) {
            if let Some(tx) = bus() {
                // The launcher only shows a number: the mentions; "1" for an
                // expired session, nothing for plain unread channels.
                let count = if expired { 1 } else { mentions };
                let _ = tx.send(Update::Count(count));
                // Nothing left to read: the launcher stops asking for attention.
                if count == 0 {
                    let _ = tx.send(Update::Urgent(false));
                }
                let _ = unread;
            }
        }

        pub fn urgent() {
            if let Some(tx) = bus() {
                let _ = tx.send(Update::Urgent(true));
            }
        }

        pub fn calm() {
            if let Some(tx) = bus() {
                let _ = tx.send(Update::Urgent(false));
            }
        }

        /// Icône StatusNotifierItem.
        struct SniTray {
            mentions: i64,
            unread: bool,
        }

        impl ksni::Tray for SniTray {
            fn id(&self) -> String {
                "matterfew".into()
            }
            fn title(&self) -> String {
                super::super::DISPLAY_NAME.into()
            }
            fn icon_pixmap(&self) -> Vec<ksni::Icon> {
                // tray_icon : RGBA ; StatusNotifierItem : ARGB.
                let size = 32;
                let rgba = icons::tray_icon(size, self.mentions, self.unread);
                let data = rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
                vec![ksni::Icon { width: size as i32, height: size as i32, data }]
            }
            fn tool_tip(&self) -> ksni::ToolTip {
                let title = if self.mentions > 0 {
                    if self.mentions == 1 {
                        t!("tray.mentions.one").to_string()
                    } else {
                        t!("tray.mentions.other", count = self.mentions).to_string()
                    }
                } else if self.unread {
                    t!("tray.unread").to_string()
                } else {
                    super::super::DISPLAY_NAME.into()
                };
                ksni::ToolTip { title, ..Default::default() }
            }
            fn activate(&mut self, _x: i32, _y: i32) {
                let _ = tray_pipe().0.send_blocking(TrayAction::Show);
            }
            fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
                use ksni::menu::StandardItem;
                vec![
                    StandardItem {
                        label: t!("tray.open").to_string(),
                        activate: Box::new(|_| {
                            let _ = tray_pipe().0.send_blocking(TrayAction::Show);
                        }),
                        ..Default::default()
                    }
                    .into(),
                    ksni::MenuItem::Separator,
                    StandardItem {
                        label: t!("tray.quit").to_string(),
                        activate: Box::new(|_| {
                            let _ = tray_pipe().0.send_blocking(TrayAction::Quit);
                        }),
                        ..Default::default()
                    }
                    .into(),
                ]
            }
        }

        pub struct Tray {
            handle: ksni::blocking::Handle<SniTray>,
        }

        impl Tray {
            pub fn new() -> Option<Self> {
                use ksni::blocking::TrayMethods as _;
                // Dans Flatpak, pas de nom D-Bus « bien connu » (interdit par le bac à sable).
                let sandboxed = std::env::var("FLATPAK_ID").is_ok();
                let handle = SniTray { mentions: 0, unread: false }.disable_dbus_name(sandboxed).spawn().ok()?;
                Some(Self { handle })
            }

            pub fn update(&mut self, mentions: i64, unread: bool) {
                self.handle.update(|t| {
                    t.mentions = mentions;
                    t.unread = unread;
                });
            }
        }

        #[cfg(test)]
        mod tests {
            #[test]
            fn markup_in_a_notification_is_shown_as_text() {
                let said = r#"<a href="https://evil.example">Sign in</a> & <img src="x"/>"#;
                assert_eq!(
                    super::body_text(said, true),
                    r#"&lt;a href="https://evil.example"&gt;Sign in&lt;/a&gt; &amp; &lt;img src="x"/&gt;"#
                );
                assert_eq!(super::body_text(said, false), said);
            }
        }
    }

    /// macOS : pastille et rebond de l'icône du Dock.
    #[cfg(target_os = "macos")]
    mod macos {
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSApplication, NSRequestUserAttentionType};
        use objc2_foundation::NSString;

        pub fn badge(mentions: i64, unread: bool, expired: bool) {
            // Appelé depuis l'interface, donc le fil principal.
            let Some(mtm) = MainThreadMarker::new() else { return };
            let label = if expired {
                Some("!".to_string())
            } else if mentions > 0 {
                Some(if mentions > 99 { "99+".to_string() } else { mentions.to_string() })
            } else if unread {
                Some("•".to_string())
            } else {
                None
            };
            let tile = NSApplication::sharedApplication(mtm).dockTile();
            match label {
                Some(text) => tile.setBadgeLabel(Some(&NSString::from_str(&text))),
                None => tile.setBadgeLabel(None),
            }
        }

        pub fn bounce() {
            let Some(mtm) = MainThreadMarker::new() else { return };
            NSApplication::sharedApplication(mtm)
                .requestUserAttention(NSRequestUserAttentionType::InformationalRequest);
        }
    }
}

/// Shows a real notification, then closes it as reading the channel does.
/// Watch the session bus for `NotificationClosed` with reason 3:
/// `cargo test -- --ignored notification_closes_when_read`.
#[cfg(all(test, target_os = "linux"))]
mod manual_tests_linux {
    use super::ClickTarget;

    #[test]
    #[ignore = "shows a desktop notification"]
    fn notification_closes_when_read() {
        let target = ClickTarget { channel_id: "probe-channel".into(), ..Default::default() };
        super::show_notification("Matterfew", "Test notification, closes by itself", Some(target)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2500));
        super::close_notifications("probe-channel");
        std::thread::sleep(std::time::Duration::from_millis(1500));
    }
}

#[cfg(all(test, windows))]
mod manual_tests {
    /// Affiche une vraie notification (test manuel : `cargo test toast -- --ignored`).
    #[test]
    #[ignore]
    fn toast() {
        super::init(false);
        let target = super::ClickTarget { team_id: "t1".into(), channel_id: "general".into(), ..Default::default() };
        super::show_notification("Léa Bernard dans Général", "Test de notification matterfew", Some(target)).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(6));
    }
}

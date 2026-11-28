//! System tray icon with a small menu.

use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub enum TrayAction {
    Show,
    ShowUpdate,
    ToggleGame,
    ReturnHome,
    Quit,
}

pub struct Tray {
    icon: TrayIcon,
    show: MenuItem,
    update: MenuItem,
    game: CheckMenuItem,
    en: bool,
    home: MenuItem,
    quit: MenuItem,
}

fn load_icon() -> Option<Icon> {
    let img = image::load_from_memory(include_bytes!("../assets/sharedesk.png"))
        .ok()?
        .into_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).ok()
}

impl Tray {
    pub fn new(en: bool) -> anyhow::Result<Self> {
        let t = |vi: &str, e: &str| if en { e.to_string() } else { vi.to_string() };
        let show = MenuItem::new(t("Mở ShareDesk", "Open ShareDesk"), true, None);
        let update = MenuItem::new(
            format!("ShareDesk {}", env!("CARGO_PKG_VERSION")),
            false,
            None,
        );
        let game = CheckMenuItem::new("Game mode", true, false, None);
        let home = MenuItem::new(t("Về máy này", "Back to this PC"), true, None);
        let quit = MenuItem::new(t("Thoát", "Quit"), true, None);
        let menu = Menu::new();
        menu.append_items(&[
            &show,
            &update,
            &PredefinedMenuItem::separator(),
            &game,
            &home,
            &PredefinedMenuItem::separator(),
            &quit,
        ])?;
        let mut b = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("ShareDesk")
            .with_menu_on_left_click(false);
        if let Some(icon) = load_icon() {
            b = b.with_icon(icon);
        }
        let icon = b.build()?;
        Ok(Self {
            icon,
            show,
            update,
            game,
            en,
            home,
            quit,
        })
    }

    pub fn set_game_mode(&self, on: bool) {
        self.game.set_checked(on);
        let _ = self.icon.set_tooltip(Some(if on {
            "ShareDesk · GAME MODE"
        } else {
            "ShareDesk"
        }));
    }

    /// Show (or clear) "update available" in the menu and tooltip.
    pub fn set_update(&self, version: Option<&str>) {
        match version {
            Some(v) => {
                let text = if self.en {
                    format!("Update to {v}…")
                } else {
                    format!("Cập nhật lên {v}…")
                };
                self.update.set_text(&text);
                self.update.set_enabled(true);
                let tip = if self.en {
                    format!("ShareDesk · version {v} available")
                } else {
                    format!("ShareDesk · có bản {v}")
                };
                let _ = self.icon.set_tooltip(Some(tip));
            }
            None => {
                self.update
                    .set_text(format!("ShareDesk {}", env!("CARGO_PKG_VERSION")));
                self.update.set_enabled(false);
            }
        }
    }

    /// Drain pending tray/menu events.
    pub fn poll(&self) -> Vec<TrayAction> {
        let mut out = Vec::new();
        while let Ok(e) = MenuEvent::receiver().try_recv() {
            if e.id == *self.show.id() {
                out.push(TrayAction::Show);
            } else if e.id == *self.update.id() {
                out.push(TrayAction::ShowUpdate);
            } else if e.id == *self.game.id() {
                out.push(TrayAction::ToggleGame);
            } else if e.id == *self.home.id() {
                out.push(TrayAction::ReturnHome);
            } else if e.id == *self.quit.id() {
                out.push(TrayAction::Quit);
            }
        }
        while let Ok(e) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                out.push(TrayAction::Show);
            }
        }
        out
    }
}

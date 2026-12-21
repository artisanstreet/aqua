use crate::decoration::{self, Style};
use crate::state::{Shell, WindowState};
use std::path::PathBuf;
use wayland_client::delegate_noop;
use wayland_client::QueueHandle;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_toplevel_decoration_v1::Mode;
use wayland_protocols_plasma::server_decoration_palette::client::{
    org_kde_kwin_server_decoration_palette::OrgKdeKwinServerDecorationPalette,
    org_kde_kwin_server_decoration_palette_manager::OrgKdeKwinServerDecorationPaletteManager,
};

pub(crate) struct FramePalette(OrgKdeKwinServerDecorationPalette);

impl Drop for FramePalette {
    fn drop(&mut self) {
        self.0.release();
    }
}

fn data_directories() -> impl Iterator<Item = PathBuf> {
    let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let home = set("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| set("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    let shared = set("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    home.into_iter()
        .chain(std::env::split_paths(&shared).collect::<Vec<_>>())
}

fn scheme(dark: bool) -> Option<String> {
    let file = match dark {
        true => "color-schemes/BreezeDark.colors",
        false => "color-schemes/BreezeLight.colors",
    };
    data_directories()
        .map(|directory| directory.join(file))
        .find(|path| path.is_file())
        .and_then(|path| path.into_os_string().into_string().ok())
}

fn apply(palette: &OrgKdeKwinServerDecorationPalette, dark: bool) -> bool {
    match scheme(dark) {
        Some(path) => {
            palette.set_palette(path);
            true
        }
        None => false,
    }
}

pub(crate) fn create(
    manager: Option<&OrgKdeKwinServerDecorationPaletteManager>,
    qh: &QueueHandle<Shell>,
    window: &WindowState,
) -> Option<FramePalette> {
    manager
        .filter(|_| decoration::requested(&window.spec) == Mode::ServerSide)
        .map(|manager| {
            let palette = manager.create(&window.core.surface, qh, ());
            apply(&palette, window.spec.dark);
            FramePalette(palette)
        })
}

pub(crate) fn follow(window: &WindowState) -> bool {
    window
        .role
        .toplevel()
        .filter(|_| window.frame.style() == Style::Server)
        .and_then(|toplevel| toplevel.palette.as_ref())
        .is_some_and(|FramePalette(palette)| apply(palette, window.spec.dark))
}

delegate_noop!(Shell: OrgKdeKwinServerDecorationPaletteManager);
delegate_noop!(Shell: OrgKdeKwinServerDecorationPalette);

use crate::looping::emit;
use crate::state::{self, Shell};
use aqua_protocol::{MaterialCapability, WindowId, WindowMaterial};
use aqua_shell::ShellEvent;
use wayland_client::protocol::wl_region::WlRegion;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{delegate_noop, Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::ext::background_effect::v1::client::ext_background_effect_manager_v1::{
    self, Capability, ExtBackgroundEffectManagerV1,
};
use wayland_protocols::ext::background_effect::v1::client::ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1;
use wayland_protocols_plasma::blur::client::org_kde_kwin_blur::OrgKdeKwinBlur;
use wayland_protocols_plasma::blur::client::org_kde_kwin_blur_manager::OrgKdeKwinBlurManager;

#[derive(Debug, Default)]
pub(crate) struct Offered {
    pub standard: Option<Standard>,
    pub kde: Option<OrgKdeKwinBlurManager>,
}

#[derive(Debug)]
pub(crate) struct Standard {
    pub manager: ExtBackgroundEffectManagerV1,
    pub blurs: bool,
}

pub(crate) enum Effect {
    Standard(ExtBackgroundEffectSurfaceV1),
    Kde {
        manager: OrgKdeKwinBlurManager,
        surface: WlSurface,
        blur: OrgKdeKwinBlur,
    },
}

impl Drop for Effect {
    fn drop(&mut self) {
        match self {
            Effect::Standard(effect) => effect.destroy(),
            Effect::Kde {
                manager,
                surface,
                blur,
            } => {
                manager.unset(surface);
                blur.release();
            }
        }
    }
}

enum Provider<'a> {
    Standard(&'a ExtBackgroundEffectManagerV1),
    Kde(&'a OrgKdeKwinBlurManager),
}

impl Offered {
    fn provider(&self) -> Option<Provider<'_>> {
        self.standard
            .as_ref()
            .filter(|standard| standard.blurs)
            .map(|standard| Provider::Standard(&standard.manager))
            .or_else(|| self.kde.as_ref().map(Provider::Kde))
    }
}

pub(crate) fn capability(shell: &Shell, requested: WindowMaterial) -> MaterialCapability {
    match (requested, shell.globals.backdrop.provider()) {
        (WindowMaterial::Solid, _) => {
            MaterialCapability::available(requested, "default opaque frame")
        }
        (WindowMaterial::Acrylic, Some(Provider::Standard(_))) => {
            MaterialCapability::available(requested, "blur through ext-background-effect-v1")
        }
        (WindowMaterial::Acrylic, Some(Provider::Kde(_))) => {
            MaterialCapability::available(requested, "blur through KWin's blur protocol")
        }
        (WindowMaterial::Acrylic, None) => {
            MaterialCapability::fallback(requested, "this compositor offers no background blur")
        }
        (WindowMaterial::Mica | WindowMaterial::Tabbed, _) => {
            MaterialCapability::fallback(requested, "DWM materials require Windows")
        }
        (WindowMaterial::Vibrancy(_), _) => {
            MaterialCapability::fallback(requested, "vibrancy requires AppKit")
        }
    }
}

pub(crate) fn apply(
    shell: &mut Shell,
    id: WindowId,
    requested: WindowMaterial,
) -> MaterialCapability {
    let capability = capability(shell, requested);
    let qh = shell.qh.clone();
    let compositor = shell
        .globals
        .compositor
        .clone()
        .expect("invariant: connect refuses compositors without wl_compositor");
    let Some(window) = shell.windows.get_mut(&id) else {
        return MaterialCapability::fallback(requested, "the window is gone");
    };
    if capability.active == WindowMaterial::Solid {
        window.backdrop = None;
        return capability;
    }
    if !window.spec.alpha_surface {
        window.backdrop = None;
        return MaterialCapability::fallback(requested, "the window was created opaque");
    }
    if window.backdrop.is_none() {
        let surface = &window.core.surface;
        let everything = compositor.create_region(&qh, ());
        everything.add(0, 0, i32::MAX, i32::MAX);
        window.backdrop = shell
            .globals
            .backdrop
            .provider()
            .map(|provider| match provider {
                Provider::Standard(manager) => {
                    let effect = manager.get_background_effect(surface, &qh, ());
                    effect.set_blur_region(Some(&everything));
                    Effect::Standard(effect)
                }
                Provider::Kde(manager) => {
                    let blur = manager.create(surface, &qh, ());
                    blur.set_region(Some(&everything));
                    blur.commit();
                    Effect::Kde {
                        manager: manager.clone(),
                        surface: surface.clone(),
                        blur,
                    }
                }
            });
        everything.destroy();
    }
    capability
}

pub(crate) fn query(requested: WindowMaterial) -> MaterialCapability {
    match state::ensure() {
        Ok(()) => state::with(|shell| capability(shell, requested)),
        Err(_) if requested == WindowMaterial::Solid => {
            MaterialCapability::available(requested, "default opaque frame")
        }
        Err(_) => MaterialCapability::fallback(requested, "no Wayland compositor to ask"),
    }
}

impl Dispatch<ExtBackgroundEffectManagerV1, ()> for Shell {
    fn event(
        state: &mut Self,
        _: &ExtBackgroundEffectManagerV1,
        event: ext_background_effect_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let ext_background_effect_manager_v1::Event::Capabilities {
            flags: WEnum::Value(flags),
        } = event
        else {
            return;
        };
        let blurs = flags.contains(Capability::Blur);
        let changed = state
            .globals
            .backdrop
            .standard
            .as_mut()
            .is_some_and(|standard| std::mem::replace(&mut standard.blurs, blurs) != blurs);
        if changed {
            for window in state.windows.values_mut() {
                window.backdrop = None;
                emit(window.id, ShellEvent::PreferencesChanged);
            }
        }
    }
}

delegate_noop!(Shell: ExtBackgroundEffectSurfaceV1);
delegate_noop!(Shell: OrgKdeKwinBlurManager);
delegate_noop!(Shell: OrgKdeKwinBlur);
delegate_noop!(Shell: WlRegion);

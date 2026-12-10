<img src="assets/repo-banner/lwq50comgxqmien3t3345tdp.png" alt="Aqua" width="100%">

**Aqua by Artisan Street.** A GPU-accelerated GUI framework in Rust. Aqua is a sans-IO state machine that aims to make developing applications faster and easier.
Native where it counts (text, input, accessibility, windowing), and free to draw whatever you want everywhere else.

**Explicit, signal-based reactivity.** Every reactivity model has its edge cases by trying to be clever. We made our very obtuse instead.

**A better alternative to keyframes.** All motion is handled as a spring curve, and renders on a seperate render thread, so your app stays smooth under load.

**Native text rendering.** Usually, your operating system knows how to render text better than us, so we simply just let them do it.

**WGSL shaders, zero runtime compilers.** A WGSL based shader core, and of course Aqua handles the translation for each target aswell.

**Deterministic all the way down.** The core has no clock, threads or I/O of its own, so any session can be recorded, replayed and compared pixel for pixel.

```rust
use aqua::state::Scope;
use aqua::style::{px, Oklch};
use aqua::theme::Appearance;
use aqua::ui::{Button, Container, Element, Text};
use aqua::window::{Backdrop, LinuxBackdrop, MacosBackdrop, Vibrancy, Window, WindowsBackdrop};
use aqua::{App, Config};

fn counter(scope: &Scope) -> Element {
    let (count, set_count) = scope.signal(0u64);
    let label = scope.derive(|deps| {
        let count = deps.track(count);
        move || format!("Clicked {} times", count.get())
    });

    Container::column()
        .gap(12)
        .padding(20)
        .child(
            Button::builder()
                .on_activate(move || set_count.update(|n| *n += 1))
                .child(Text::new(label)),
        )
        .into()
}

fn main() -> Result<(), aqua::Error> {
    let bg = Oklch::new(0.18, 0.008, 260.0);
    App::new()
        .config(
            Config::new("com.artisanstreet.counter").window(
                Window::new()
                    .title("Counter")
                    .size(px(480.0), px(320.0))
                    .appearance(Appearance::Dark)
                    .backdrop(
                        Backdrop::solid(bg)
                            .windows(WindowsBackdrop::Mica)
                            .macos(MacosBackdrop::Vibrancy(Vibrancy::UnderWindow))
                            .linux(LinuxBackdrop::Solid(bg))
                            .fallback(bg),
                    ),
            ),
        )
        .run(counter)
}
```

Aqua is not published on crates.io. You can pin it from this GitHub repository.

---

#### About contributing
We welcome you to open issues for bugs and issues, or feature requests. Pull requests are closed and we do not
accept them from anyone but Artisan Street staff. AI written or assisted issues are welcome.

#### About licensing
Aqua is licensed under [BSD-3](LICENSE).

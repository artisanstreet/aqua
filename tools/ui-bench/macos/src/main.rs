#[cfg(target_os = "macos")]
mod driver;
#[cfg(target_os = "macos")]
mod run;

#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    run::suite()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("This runner requires macOS");
    std::process::exit(1);
}

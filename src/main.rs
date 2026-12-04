#[cfg(target_os = "macos")]
fn main() {
    winny::macos::app::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("winny currently runs on macOS only.");
    std::process::exit(1);
}

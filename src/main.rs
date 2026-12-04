#[cfg(target_os = "macos")]
fn main() {
    use winny::app;
    use winny::config::keychain;

    match std::env::args().nth(1).as_deref() {
        Some("set-key") => match keychain::set_key() {
            Ok(message) => println!("{message}"),
            Err(message) => {
                eprintln!("{message}");
                std::process::exit(1);
            }
        },
        // Launch Services may pass arguments of its own, so others are ignored.
        _ => app::run(),
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("winny currently runs on macOS only.");
    std::process::exit(1);
}

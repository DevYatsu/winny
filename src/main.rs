#[cfg(target_os = "macos")]
fn main() {
    use winny::app;
    use winny::config::keychain;
    use winny::tools::windows::webview;

    match std::env::args().nth(1).as_deref() {
        Some("set-key") => match keychain::set_key() {
            Ok(message) => println!("{message}"),
            Err(message) => {
                eprintln!("{message}");
                std::process::exit(1);
            }
        },
        Some("--window") => {
            if let Some(id) = std::env::args().nth(2) {
                let focus = std::env::args().any(|arg| arg == "--focus");
                webview::run_app_host(&id, focus);
            }
        }
        // Launch Services may pass arguments of its own, so others are ignored.
        _ => {
            if let Some(id) = webview::bundle_window_id() {
                webview::run_app_host(&id, true);
            }
            app::run();
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("winny currently runs on macOS only.");
    std::process::exit(1);
}

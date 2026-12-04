//! Checks a custom window at run time: the page loads, its saved data comes
//! back, and it cannot reach the network or leave the page.
//!
//! `HOME=<scratch folder> cargo run --example check_window` prints the page's
//! report and exits. It never uses the real home folder's windows.

#[cfg(target_os = "macos")]
fn main() {
    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    use objc2_foundation::NSTimer;
    use winny::tools::windows::store::WindowStore;
    use winny::tools::windows::webview as custom_window;
    use winny::tools::windows::{WindowChrome, WindowInfo};

    const PAGE: &str = r#"<!doctype html><title>check</title><p id=p>hi</p><script>
    const report = { seen: window.winny.data, fetch: "pending", image: "pending" };
    const done = () => window.winny.save(report);
    fetch("https://example.com/").then(() => report.fetch = "reached")
        .catch(() => report.fetch = "blocked").finally(done);
    const img = new Image();
    img.onload = () => { report.image = "reached"; done(); };
    img.onerror = () => { report.image = "blocked"; done(); };
    img.src = "https://example.com/favicon.ico";
    setTimeout(() => { location.href = "https://example.com/"; }, 300);
    setTimeout(() => { report.still_here = document.getElementById("p") !== null; done(); }, 1200);
    </script>"#;

    let store = WindowStore::user().expect("HOME");
    store.save_page("check", PAGE).unwrap();
    store
        .save_info(
            "check",
            &WindowInfo {
                title: "Check".into(),
                width: 300,
                height: 200,
                open: true,
                chrome: WindowChrome::Integrated,
                floating: false,
                resizable: true,
            },
        )
        .unwrap();
    store.save_data("check", r#"{"earlier":true}"#).unwrap();

    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    custom_window::show("check");
    let finish = RcBlock::new(move |_| {
        println!("{}", store.data("check").unwrap_or_default());
        custom_window::hide("check");
        println!(
            "open after close: {:?}",
            store.info("check").map(|i| i.open)
        );
        std::process::exit(0);
    });
    // SAFETY: the block runs on this thread's run loop, which is the main one.
    let _timer =
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(3.0, false, &finish) };
    app.run();
}

#[cfg(not(target_os = "macos"))]
fn main() {}

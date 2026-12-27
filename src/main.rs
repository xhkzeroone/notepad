rust_i18n::i18n!("locales", fallback = "en");

/// Translate by key, returns `String` (`rust_i18n::t!` returns `Cow`).
macro_rules! tr {
    ($($t:tt)*) => { rust_i18n::t!($($t)*).into_owned() };
}

mod app;
mod dialogs;
mod doc;
mod editor;
mod find;
mod menu;
mod session;
mod settings;

/// Started by "New window": begin with an empty tab, do not take over other sessions.
pub const NEW_WINDOW_ARG: &str = "--new-window";
/// `--take <session folder>`: open with the tab torn off another window.
pub const TAKE_ARG: &str = "--take";

fn main() -> eframe::Result {
    let mut files = vec![];
    let mut adopt = session::Adopt::All;
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        if a == NEW_WINDOW_ARG {
            adopt = session::Adopt::None;
        } else if a == TAKE_ARG {
            adopt = args
                .next()
                .map_or(session::Adopt::None, |d| session::Adopt::Only(d.into()));
        } else if let Some(s) = a.to_str().and_then(|s| s.strip_prefix("file://")) {
            files.push(std::path::PathBuf::from(percent_decode(s)));
        } else {
            let p = std::path::PathBuf::from(a);
            files.push(std::path::absolute(&p).unwrap_or(p));
        }
    }
    let settings = settings::Settings::load();
    settings::init_language(&settings);
    let opts = w11ui::chrome::native_options("Notepad", "w11notepad", [900.0, 640.0]);
    eframe::run_native(
        "w11notepad",
        opts,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, settings, files, adopt)))),
    )
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

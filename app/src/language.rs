//! The language of the app: the one of the system, until the user picks another.

/// Those the Sharkord client has. The app's own screens have the first two.
const KNOWN: [&str; 9] = ["en", "ru", "cs", "es", "fr", "it", "zh", "pt-BR", "tr"];

/// As the system calls it, such as `ru-RU`.
pub fn of_system() -> String {
    sys_locale::get_locale()
        .filter(|locale| locale.starts_with(|c: char| c.is_ascii_alphabetic()))
        .filter(|locale| !matches!(locale.as_str(), "C" | "POSIX"))
        // Linux says ru_RU.UTF-8
        .map(|locale| {
            locale
                .split(['.', '@'])
                .next()
                .unwrap_or_default()
                .replace('_', "-")
        })
        .filter(|locale| locale != "C")
        .unwrap_or_else(|| "en-US".into())
}

fn find(locale: &str) -> &'static str {
    let primary = |code: &str| code.split('-').next().unwrap_or_default().to_lowercase();

    KNOWN
        .into_iter()
        .find(|code| primary(code) == primary(locale))
        .unwrap_or("en")
}

/// What the pages of the servers are told. `chosen` is the user's setting.
pub fn of_pages(chosen: Option<&str>) -> &'static str {
    match chosen {
        Some(chosen) => find(chosen),
        None => find(&of_system()),
    }
}

/// What the app's own screens and the tray are in.
pub fn of_app(chosen: Option<&str>) -> &'static str {
    match of_pages(chosen) {
        "ru" => "ru",
        _ => "en",
    }
}

/// For the scripts of the app's own windows, which draw before they can ask.
pub fn script(chosen: Option<&str>) -> String {
    format!("window.__sharkordLanguage = '{}';", of_app(chosen))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_the_client_has() {
        assert_eq!(find("ru-RU"), "ru");
        assert_eq!(find("pt-PT"), "pt-BR");
        assert_eq!(find("de-DE"), "en");
        assert_eq!(of_app(Some("fr")), "en");
        assert_eq!(of_app(Some("ru")), "ru");
    }
}

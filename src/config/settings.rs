//! Changing settings: recognizing the spoken request, and editing the config
//! text without losing what the user wrote around the values.

use super::{self as config, Config, Provider};

/// The tool through which the model opens the settings window.
pub const OPEN_SETTINGS: &str = "open_settings";

/// The word for "settings" in languages Apple's recognizer offers.
const NOUNS: &[&str] = &[
    "settings",
    "setting",
    "preferences",
    "configuration",
    "paramètres",
    "paramètre",
    "parametres",
    "parametre",
    "réglages",
    "reglages",
    "préférences",
    "einstellungen",
    "ajustes",
    "configuración",
    "preferencias",
    "impostazioni",
    "preferenze",
    "configurações",
    "definições",
    "preferências",
    "instellingen",
    "inställningar",
    "indstillinger",
    "innstillinger",
    "asetukset",
    "ustawienia",
    "ayarlar",
    "настройки",
    "параметры",
    "налаштування",
    "الإعدادات",
    "الاعدادات",
    "إعدادات",
    "اعدادات",
    "הגדרות",
    "सेटिंग्स",
    "सेटिंग",
    "設定",
    "设置",
    "設置",
    "打开设置",
    "打開設定",
    "設定を開いて",
    "설정",
    "การตั้งค่า",
    "cài đặt",
    "pengaturan",
    "tetapan",
    "ρυθμίσεις",
    "nastavení",
    "nastavenia",
    "beállítások",
    "setări",
    "configuració",
    "postavke",
];

/// Words that may surround the noun: verbs, articles and politeness.
const FILLERS: &[&str] = &[
    "open",
    "show",
    "the",
    "my",
    "winny",
    "please",
    "ouvre",
    "ouvrir",
    "ouvrez",
    "affiche",
    "afficher",
    "montre",
    "les",
    "mes",
    "la",
    "le",
    "öffne",
    "öffnen",
    "zeige",
    "die",
    "meine",
    "bitte",
    "abre",
    "abrir",
    "muestra",
    "los",
    "las",
    "mis",
    "apri",
    "mostra",
    "le",
    "mie",
    "abra",
    "as",
    "minhas",
    "de",
    "mostre",
    "открой",
    "설정",
    "열어",
    "열어줘",
];

/// Whether the whole utterance asks for the settings. A request that merely
/// mentions settings, such as "open Spotify settings", does not.
pub fn is_settings_request(transcript: &str) -> bool {
    let cleaned: String = transcript
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_punctuation() || "。！？、，¿¡«»…’".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    // Every run of words that has only fillers around it is a candidate.
    (0..words.len()).any(|from| {
        words[..from].iter().all(|w| FILLERS.contains(w))
            && (from + 1..=words.len()).any(|to| {
                words[to..].iter().all(|w| FILLERS.contains(w))
                    && NOUNS.contains(&words[from..to].join(" ").as_str())
            })
    })
}

/// The values the settings window edits.
#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    pub provider: Provider,
    pub endpoint: String,
    pub model: String,
    /// Empty follows the system language.
    pub language: String,
    pub hotkey: String,
}

impl Form {
    pub fn of(config: &Config) -> Self {
        Self {
            provider: config.provider,
            endpoint: config.endpoint.clone(),
            model: config.model.clone(),
            language: config.language.clone().unwrap_or_default(),
            hotkey: config.hotkey.clone(),
        }
    }
}

/// Whether `line` assigns `key`.
pub fn assigns(line: &str, key: &str) -> bool {
    line.trim_start()
        .strip_prefix(key)
        .is_some_and(|rest| rest.trim_start().starts_with('='))
}

/// `text` with the form's values. Comments and other lines stay. An endpoint
/// or model that is empty or a provider's default is left out, so that it
/// follows the chosen provider.
pub fn edit(text: &str, form: &Form) -> String {
    let defaults = Provider::ALL.map(config::defaults);
    let custom = |value: &str, default: fn(&(&'static str, &'static str)) -> &'static str| {
        let value = value.trim();
        (!value.is_empty() && !defaults.iter().any(|d| default(d) == value))
            .then(|| value.to_owned())
    };
    let filled = |value: &str| (!value.trim().is_empty()).then(|| value.trim().to_owned());
    let values = [
        ("provider", Some(form.provider.name().to_owned())),
        ("endpoint", custom(&form.endpoint, |d| d.0)),
        ("model", custom(&form.model, |d| d.1)),
        ("language", filled(&form.language)),
        ("hotkey", filled(&form.hotkey)),
    ];
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    for (key, value) in values {
        let at = lines.iter().position(|line| assigns(line, key));
        lines.retain(|line| !assigns(line, key));
        if let Some(value) = value {
            let line = format!("{key} = {}", toml::Value::String(value));
            lines.insert(at.unwrap_or(lines.len()).min(lines.len()), line);
        }
    }
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asking_for_settings_is_recognized_in_several_languages() {
        for yes in [
            "Settings",
            "open the settings.",
            "Paramètres",
            "ouvre les paramètres",
            "Einstellungen öffnen",
            "abre los ajustes",
            "настройки",
            "設定",
            "सेटिंग्स",
            "cài đặt",
        ] {
            assert!(is_settings_request(yes), "{yes}");
        }
        for no in [
            "",
            "open",
            "open Spotify settings",
            "what are the settings of git",
            "ouvre les paramètres de Safari",
        ] {
            assert!(!is_settings_request(no), "{no}");
        }
    }

    #[test]
    fn editing_keeps_comments_and_follows_provider_defaults() {
        let old = "# mine\nprovider = \"responses\"\nendpoint = \"https://api.mistral.ai/v1\"\n";
        let mut form = Form::of(&Config::parse(old).unwrap());
        form.provider = Provider::Anthropic;
        form.language = " fr-FR ".into();
        let new = edit(old, &form);
        assert!(
            new.starts_with("# mine\nprovider = \"anthropic\"\n"),
            "{new}"
        );
        let config = Config::parse(&new).unwrap();
        assert_eq!(config.endpoint, config::ANTHROPIC_ENDPOINT);
        assert_eq!(config.language.as_deref(), Some("fr-FR"));
    }

    #[test]
    fn custom_values_are_written_and_escaped() {
        let mut form = Form::of(&Config::default());
        form.endpoint = "http://localhost:8080/v1".into();
        form.model = "a \"quoted\" model".into();
        let config = Config::parse(&edit("", &form)).unwrap();
        assert_eq!(config.endpoint, form.endpoint);
        assert_eq!(config.model, form.model);
    }
}

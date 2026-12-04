//! Which speech languages to offer: the user's own, not every language the
//! recognizer knows.

/// A language the settings window offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    /// A tag the recognizer supports, such as `fr-FR`.
    pub tag: String,
    /// Its on-device model is downloaded, so recognition works at once.
    pub ready: bool,
}

/// `de_DE` and `de-DE` name the same locale.
fn normalize(tag: &str) -> String {
    tag.replace('_', "-")
}

fn language(tag: &str) -> &str {
    tag.split('-').next().unwrap_or(tag)
}

fn region(tag: &str) -> Option<&str> {
    tag.split('-').nth(1)
}

/// Matches each of the user's languages to a tag the recognizer supports. A
/// system language such as `de-FR` (German, with France's formats) has no
/// recognizer of its own: it takes the downloaded German, then the German of
/// Germany (`de-DE`), then any German. Downloaded languages are always offered,
/// first; the others follow in the user's order.
pub fn offer(user: &[String], supported: &[String], installed: &[String]) -> Vec<Offer> {
    let supported: Vec<String> = supported.iter().map(|t| normalize(t)).collect();
    let installed: Vec<String> = installed.iter().map(|t| normalize(t)).collect();
    let mut tags: Vec<String> = Vec::new();
    let mut add = |tag: String| {
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    };
    for tag in &installed {
        if supported.contains(tag) {
            add(tag.clone());
        }
    }
    for wanted in user.iter().map(|t| normalize(t)) {
        let lang = language(&wanted);
        let same: Vec<&String> = supported.iter().filter(|t| language(t) == lang).collect();
        let home = format!("{lang}-{}", lang.to_uppercase());
        let pick = same
            .iter()
            .find(|t| ***t == wanted)
            .or_else(|| same.iter().find(|t| installed.contains(t)))
            .or_else(|| same.iter().find(|t| region(t) == region(&wanted)))
            .or_else(|| same.iter().find(|t| ***t == home))
            .or_else(|| same.first());
        if let Some(tag) = pick {
            add((*tag).clone());
        }
    }
    let mut offers: Vec<Offer> = tags
        .into_iter()
        .map(|tag| Offer {
            ready: installed.contains(&tag),
            tag,
        })
        .collect();
    // Stable: ready ones first, each group in the order found.
    offers.sort_by_key(|offer| !offer.ready);
    offers
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(list: &[&str]) -> Vec<String> {
        list.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn the_users_languages_map_to_supported_ones() {
        let supported = tags(&[
            "de-AT", "de-CH", "de-DE", "en-GB", "en-US", "fr-CA", "fr-FR", "ar-SA", "ja-JP",
        ]);
        let offers = offer(
            &tags(&["de-FR", "en-US", "fr-FR", "ar-FR", "de_DE"]),
            &supported,
            &tags(&["de-DE", "en-US"]),
        );
        let shown: Vec<(&str, bool)> = offers.iter().map(|o| (o.tag.as_str(), o.ready)).collect();
        assert_eq!(
            shown,
            [
                ("de-DE", true),
                ("en-US", true),
                ("fr-FR", false),
                ("ar-SA", false)
            ]
        );
    }

    #[test]
    fn unknown_languages_are_left_out() {
        assert!(offer(&tags(&["xx-YY"]), &tags(&["en-US"]), &[]).is_empty());
    }
}

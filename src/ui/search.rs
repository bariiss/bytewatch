//! Finds apps and connections by what the user types.
//!
//! Every word has to match somewhere: in the app's name, in what started it, or
//! in one of its connections (site, network, country, AS number, address or port).

use crate::geo;
use crate::i18n::Language;
use crate::model::{AppId, AppTraffic, Connection, Remote};

/// The words of a query, ready to compare.
#[derive(Debug)]
pub struct Search {
    words: Vec<String>,
    /// Countries are found by their name in this language and in English.
    language: Language,
}

/// Why an app is in the results.
#[derive(Debug, PartialEq)]
pub enum Match {
    Name,
    /// The busiest matching connection, and the words that only it explains.
    Connection(Option<Remote>, String),
}

impl Search {
    pub fn new(query: &str, language: Language) -> Self {
        Self { words: fold(query).split_whitespace().map(str::to_owned).collect(), language }
    }

    pub fn app(&self, id: &AppId, app: &AppTraffic) -> Option<Match> {
        let name = fold(&id.to_string());
        let rest: Vec<_> = self.words.iter().filter(|word| !contains(&name, word)).collect();
        if rest.is_empty() {
            return Some(Match::Name);
        }
        let found = app.connections.iter().filter(|(remote, connection)| {
            let text = self.connection_text(**remote, connection);
            rest.iter().all(|word| contains(&text, word))
        });
        let (remote, _) = found.max_by_key(|(remote, connection)| (connection.total.sum(), **remote))?;
        let words: Vec<_> = rest.into_iter().map(String::as_str).collect();
        Some(Match::Connection(*remote, words.join(" ")))
    }

    pub fn connection(&self, remote: Option<Remote>, connection: &Connection) -> bool {
        self.words.is_empty() || {
            let text = self.connection_text(remote, connection);
            self.words.iter().all(|word| contains(&text, word))
        }
    }

    fn connection_text(&self, remote: Option<Remote>, connection: &Connection) -> String {
        let texts = self.language.texts();
        let Some(remote) = remote else { return fold(texts.unknown_address) };
        let country = geo::place(remote.address).country;
        let code = country.map_or("", |country| country.code());
        let local = if geo::is_local(remote.address) { texts.local_network } else { "" };
        let country = country.map_or(local, |country| country.name(self.language));
        let site = connection.site.as_deref().unwrap_or_default();
        fold(&format!("{site} {} {country} {code} {remote}", geo::describe(remote.address)))
    }
}

/// Short words only match the start of a word, so that "us" finds the United
/// States and not every name with these letters in it.
fn contains(text: &str, word: &str) -> bool {
    if word.chars().count() > 2 {
        text.contains(word)
    } else {
        text.split(|c: char| !c.is_alphanumeric()).any(|part| part.starts_with(word))
    }
}

/// Lower case without accents: "Türkiye" and "turkiye" are the same.
fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .map(|c| match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'è'..='ë' | 'ē' | 'ę' | 'ě' => 'e',
            'ğ' => 'g',
            'ì'..='ï' | 'ī' | 'ı' => 'i',
            'ł' => 'l',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
            'ř' => 'r',
            'ś' | 'ş' | 'š' | 'ș' => 's',
            'ţ' | 'ť' | 'ț' => 't',
            'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            other => other,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Connection, Protocol};

    fn remote(address: &str) -> Option<Remote> {
        Some(Remote { address: address.parse().unwrap(), port: 443, protocol: Protocol::Tcp })
    }

    fn find(query: &str) -> Option<Match> {
        let id = AppId { name: "curl".into(), via: vec!["npm".into(), "Terminal".into()] };
        let mut app = AppTraffic::default();
        for address in ["1.1.1.1", "193.140.0.1", "192.168.1.20"] {
            app.connections.insert(remote(address), Connection::default());
        }
        let mut named = Connection::default();
        named.site = Some("dns.example".into());
        app.connections.insert(remote("9.9.9.9"), named);
        Search::new(query, Language::Turkish).app(&id, &app)
    }

    #[test]
    fn finds_apps_by_name_and_starter() {
        for query in ["", "CURL", "npm", "term curl"] {
            assert_eq!(find(query), Some(Match::Name), "{query}");
        }
        assert_eq!(find("firefox"), None);
    }

    #[test]
    fn finds_apps_by_connection() {
        let cloudflare = |words: &str| Some(Match::Connection(remote("1.1.1.1"), words.into()));
        assert_eq!(find("cloudflare"), cloudflare("cloudflare"));
        assert_eq!(find("curl as13335"), cloudflare("as13335"));
        assert_eq!(find("1.1.1.1"), cloudflare("1.1.1.1"));
        assert_eq!(find("turkiye"), Some(Match::Connection(remote("193.140.0.1"), "turkiye".into())));
        assert_eq!(find("TR"), Some(Match::Connection(remote("193.140.0.1"), "tr".into())));
        for query in ["united", "amerika"] {
            assert!(matches!(find(query), Some(Match::Connection(..))), "{query}");
        }
        assert_eq!(find("local"), Some(Match::Connection(remote("192.168.1.20"), "local".into())));
        assert_eq!(find("dns.example"), Some(Match::Connection(remote("9.9.9.9"), "dns.example".into())));
        // Both words have to fit the same connection.
        assert_eq!(find("cloudflare turkiye"), None);
    }

    #[test]
    fn ignores_case_and_accents() {
        assert_eq!(fold("TÜRKİYE Işık Čeština"), "turkiye isik cestina");
        assert!(contains("united states us", "us") && !contains("focus", "us"));
    }
}

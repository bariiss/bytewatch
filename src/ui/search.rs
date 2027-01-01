//! Finds apps and connections by what the user types.
//!
//! Every word has to match somewhere: in the app's name, in what started it, or
//! in one of its connections (site, network, country, AS number, address, port or
//! the way it takes).

use crate::geo;
use crate::i18n::{Language, Texts};
use crate::model::{AppId, AppTraffic, Connection, Destination, Grouping, OpenPort, Reach, Remote, Route};

/// The words of a query, ready to compare.
#[derive(Debug)]
pub struct Search {
    words: Vec<String>,
    exact: Option<(Grouping, Destination)>,
    /// Countries are found by their name in this language and in English.
    language: Language,
}

/// Why an app is in the results.
#[derive(Clone, Debug, PartialEq)]
pub enum Match {
    Name,
    /// The busiest matching connection, and the words that only it explains.
    Connection(Option<Remote>, String),
}

impl Search {
    pub fn new(query: &str, language: Language) -> Self {
        Self { words: fold(query).split_whitespace().map(str::to_owned).collect(), language, exact: None }
    }

    pub(super) fn for_program(mut self, name: &str) -> Self {
        let name = fold(name);
        self.words
            .retain(|word| !word.strip_prefix("app:").is_some_and(|v| !v.is_empty() && name.contains(v)));
        self
    }

    pub fn exact(grouping: Grouping, destination: Destination, language: Language) -> Self {
        Self { words: Vec::new(), language, exact: Some((grouping, destination)) }
    }

    pub fn app(&self, id: &AppId, app: &AppTraffic) -> Option<Match> {
        if let Some((_, destination)) = self.exact {
            let (&remote, _) = app
                .connections
                .iter()
                .filter(|(remote, c)| self.connection(**remote, c))
                .max_by_key(|(remote, c)| (c.total.sum(), **remote))?;
            return Some(Match::Connection(remote, destination_query(&destination, self.language)));
        }
        let name = fold(&id.to_string());
        let mut rest = Vec::new();
        for word in &self.words {
            if let Some(pattern) = word.strip_prefix("app:") {
                if pattern.is_empty() || !name.contains(pattern) {
                    return None;
                }
            } else if word.contains(':') || !contains(&name, word) {
                rest.push(word);
            }
        }
        if rest.is_empty() {
            return Some(Match::Name);
        }
        let found = app.connections.iter().filter(|(remote, connection)| {
            let text = self.connection_text(**remote, connection);
            rest.iter().all(|word| matches_word(word, &text, **remote, connection))
        });
        let (remote, _) = found.max_by_key(|(remote, connection)| (connection.total.sum(), **remote))?;
        let words: Vec<_> = rest.into_iter().map(String::as_str).collect();
        Some(Match::Connection(*remote, words.join(" ")))
    }

    pub fn connection(&self, remote: Option<Remote>, connection: &Connection) -> bool {
        if let Some((grouping, destination)) = self.exact {
            return Destination::for_remote(remote, grouping) == destination;
        }
        self.words.is_empty() || {
            let text = self.connection_text(remote, connection);
            self.words.iter().all(|word| matches_word(word, &text, remote, connection))
        }
    }

    pub(super) fn sample(&self, app: &str, remote: Option<Remote>, c: &Connection) -> bool {
        let text = self.connection_text(remote, c);
        self.words.iter().all(|word| {
            if let Some(pattern) = word.strip_prefix("app:") {
                !pattern.is_empty() && fold(app).contains(pattern)
            } else {
                matches_word(word, &text, remote, c)
            }
        })
    }

    pub fn port(&self, open: &OpenPort) -> bool {
        let texts = self.language.texts();
        let reach = match open.reach {
            Reach::ThisComputer => texts.this_computer,
            Reach::Network => texts.your_network,
        };
        let processes = open.process_label().unwrap_or_default();
        let text = fold(&format!("{} {} {reach} {processes}", open.app, open.port));
        self.words.iter().all(|word| contains(&text, word))
    }

    pub fn destination(&self, destination: &Destination) -> bool {
        let detail = match destination {
            Destination::Country(country) => {
                format!("{} {}", country.code(), country.name(Language::English))
            }
            Destination::Network(network) => format!("AS{}", network.number),
            Destination::NoCountry
            | Destination::NoNetwork
            | Destination::LocalNetwork
            | Destination::Unknown => String::new(),
        };
        let text = fold(&format!("{} {detail}", destination_name(destination, self.language)));
        self.words.iter().all(|word| match word.split_once(':') {
            Some(("country", code)) => matches!(destination, Destination::Country(c) if c.code().eq_ignore_ascii_case(code)),
            Some(("asn", value)) => matches!(destination, Destination::Network(n) if value.trim_start_matches("as").parse().ok()==Some(n.number)),
            Some(("status", "unknown")) => *destination == Destination::Unknown,
            _ => contains(&text, word),
        })
    }

    fn connection_text(&self, remote: Option<Remote>, connection: &Connection) -> String {
        let texts = self.language.texts();
        let Some(remote) = remote else {
            let protocol = if exclusively_udp(connection) { "UDP" } else { "" };
            return fold(&format!("{} {} {protocol}", texts.unknown_address, texts.peer_unavailable));
        };
        let country = geo::place(remote.address).country;
        let code = country.map_or_default(|country| country.code());
        let local = if geo::is_local(remote.address) { texts.local_network } else { "" };
        let country = country.map_or(local, |country| country.name(self.language));
        let site = connection.site.as_deref().unwrap_or_default();
        let route = match connection.route {
            Some(Route::Vpn) => "vpn",
            Some(Route::WiFi) => "wifi wi-fi",
            Some(Route::Cable) => "cable ethernet",
            Some(Route::Mobile) => "mobile",
            None => "",
        };
        let route_name = connection.route.map_or_default(|route| route_name(route, texts));
        let network = geo::describe(remote.address);
        let readable = if remote.is_readable() { texts.not_encrypted } else { "" };
        fold(&format!("{readable} {site} {network} {country} {code} {remote} {route} {route_name}"))
    }
}

fn exclusively_udp(c: &Connection) -> bool {
    !c.udp_without_peer.is_zero() && c.udp_without_peer == c.total
}

fn threshold(value: u64, expression: &str) -> bool {
    let (op, input) = [">=", "<=", ">", "<", "="]
        .into_iter()
        .find_map(|op| expression.strip_prefix(op).map(|input| (op, input)))
        .unwrap_or(("=", expression));
    let Some(bytes) = crate::units::PLAIN.parse_bytes(input) else { return false };
    match op {
        ">" => value > bytes,
        "<" => value < bytes,
        ">=" => value >= bytes,
        "<=" => value <= bytes,
        _ => value == bytes,
    }
}

/// Require all peer predicates on the same connection. In particular a
/// mixed missing-address row must not be presented as entirely UDP.
fn matches_word(word: &str, text: &str, remote: Option<Remote>, c: &Connection) -> bool {
    let Some((key, value)) = word.split_once(':') else { return contains(text, word) };
    match key {
        "app" => false,
        "protocol" => remote.map_or_else(
            || value == "udp" && exclusively_udp(c),
            |r| r.protocol.to_string().eq_ignore_ascii_case(value),
        ),
        "country" => remote
            .and_then(|r| geo::place(r.address).country)
            .is_some_and(|country| country.code().eq_ignore_ascii_case(value)),
        "asn" => remote
            .and_then(|r| geo::place(r.address).network)
            .is_some_and(|n| value.trim_start_matches("as").parse().ok() == Some(n.number)),
        "route" => matches!(
            (value, c.route),
            ("vpn", Some(Route::Vpn))
                | ("wifi" | "wi-fi", Some(Route::WiFi))
                | ("mobile", Some(Route::Mobile))
                | ("cable" | "ethernet", Some(Route::Cable))
        ),
        "port" => remote.is_some_and(|r| r.port != 0 && value.parse().ok() == Some(r.port)),
        "upload" => threshold(c.total.tx, value),
        "download" => threshold(c.total.rx, value),
        "status" => match value {
            "unknown" => remote.is_none(),
            "known" => remote.is_some(),
            "active" => c.rate.rx + c.rate.tx > 0.,
            "local" => remote.is_some_and(|r| geo::is_local(r.address)),
            _ => false,
        },
        _ => contains(text, word), // Includes IPv6 literals.
    }
}

pub fn destination_name(destination: &Destination, language: Language) -> &'static str {
    match destination {
        Destination::NoCountry => language.texts().no_country,
        Destination::NoNetwork => language.texts().no_asn,
        Destination::Unknown => language.texts().unknown_address,
        Destination::LocalNetwork => language.texts().local_network,
        Destination::Country(country) => country.name(language),
        Destination::Network(network) => network.name,
    }
}

/// What to search for to find the apps behind a destination.
pub fn destination_query(destination: &Destination, language: Language) -> String {
    match destination {
        Destination::Network(network) => format!("AS{}", network.number),
        _ => destination_name(destination, language).to_owned(),
    }
}

pub fn route_name(route: Route, texts: &Texts) -> &'static str {
    match route {
        Route::Vpn => texts.vpn,
        Route::WiFi => texts.wifi,
        Route::Cable => texts.cable,
        Route::Mobile => texts.mobile_data,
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
pub(super) fn fold(text: &str) -> String {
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
    use std::assert_matches;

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
        named.route = Some(Route::Vpn);
        app.connections.insert(remote("9.9.9.9"), named);
        Search::new(query, Language::Turkish).app(&id, &app)
    }

    #[test]
    fn structured_queries_match_one_peer_and_never_inflate_udp() {
        let mut c = Connection::default();
        c.route = Some(Route::Vpn);
        c.total.tx = 1_500_000;
        let matches = |query: &str, r, c: &Connection| Search::new(query, Language::English).connection(r, c);
        assert!(matches(
            "country:US asn:AS15169 protocol:tcp route:vpn upload:>1MB port:443",
            remote("8.8.8.8"),
            &c
        ));
        assert!(!matches("upload:>1.5MB", remote("8.8.8.8"), &c));
        assert!(!matches("upload:>oops", None, &c));
        assert!(matches("status:unknown", None, &c));
        assert!(find("app:curl country:TR").is_some());
        assert!(find("app:mail country:TR").is_none());
        c.udp_without_peer.tx = 1;
        assert!(!matches("protocol:udp", None, &c));
        assert!(!matches("udp", None, &c));
        c.udp_without_peer = c.total;
        assert!(matches("protocol:udp", None, &c));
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
            assert_matches!(find(query), Some(Match::Connection(..)), "{query}");
        }
        assert_eq!(find("local"), Some(Match::Connection(remote("192.168.1.20"), "local".into())));
        assert_eq!(find("dns.example"), Some(Match::Connection(remote("9.9.9.9"), "dns.example".into())));
        for query in ["vpn", "VPN dns"] {
            assert_matches!(find(query), Some(Match::Connection(found, _)) if found == remote("9.9.9.9"));
        }
        // Both words have to fit the same connection.
        assert_eq!(find("cloudflare turkiye"), None);
    }

    #[test]
    fn finds_ports() {
        let open = OpenPort {
            app: "postgres".into(),
            path: String::new(),
            pids: vec![420],
            port: 5432,
            reach: Reach::Network,
        };
        let finds = |query| Search::new(query, Language::English).port(&open);
        assert!(finds("postgres PID 420"));
        assert!(finds("") && finds("5432") && finds("Postgres 54") && finds("your network"));
        assert!(!finds("computer") && !finds("80"));
    }

    #[test]
    fn ignores_case_and_accents() {
        assert_eq!(fold("TÜRKİYE Işık Čeština"), "turkiye isik cestina");
        assert!(contains("united states us", "us") && !contains("focus", "us"));
    }
}

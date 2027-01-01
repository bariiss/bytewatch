//! How measurements travel from one computer to another: one line of JSON for each.
//!
//! Programs and open ports are sent when they are new, not every time. What arrives is
//! not trusted: it ends up in a window and must not be able to grow without end.

use crate::collect::{Notice, Update, clean_name, remove_control_characters};
use crate::json::{Value, object, parse};
use crate::model::{AppId, Listener, Owner, Protocol, Quality, Reading, Remote, Route, Traffic, Usage};
use std::collections::HashMap;
use std::sync::Arc;

/// Changes when an older Bytewatch could misunderstand the lines.
const FORMAT: u64 = 1;
/// Programs known at a time. After that, both sides start again.
const MAX_PROGRAMS: usize = 5000;
const LONGEST_NAME: usize = 200;
const LONGEST_PATH: usize = 4096;
/// Open ports, and connections with traffic, in one line.
const MAX_ENTRIES: usize = 50_000;
/// Programs that started another one, and so on.
const MAX_STARTERS: usize = 32;

const ROUTES: [(Route, &str); 4] =
    [(Route::Vpn, "vpn"), (Route::WiFi, "wifi"), (Route::Cable, "cable"), (Route::Mobile, "mobile")];
const NOTICES: [(Notice, &str); 4] = [
    (Notice::MacTotalsOnly, "mac-totals-only"),
    (Notice::WindowsNeedsAdmin, "windows-needs-admin"),
    (Notice::WindowsTotalsOnly, "windows-totals-only"),
    (Notice::LinuxLimited, "linux-limited"),
];

/// What the first line says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hello {
    pub version: String,
    /// The system does not say which ports its own services keep open.
    pub hides_system_ports: bool,
}

/// The first line, which tells the measurements from what a login prints.
pub fn hello(hides_system_ports: bool) -> String {
    let fields = [
        ("bytewatch", env!("CARGO_PKG_VERSION").into()),
        ("format", FORMAT.into()),
        ("hides_system_ports", hides_system_ports.into()),
    ];
    object(fields).to_string()
}

/// `None` when the line is something else. An error is the version of a Bytewatch that
/// speaks differently.
pub fn read_hello(line: &str) -> Option<Result<Hello, String>> {
    let line = parse(line.trim())?;
    let version = text(line.get("bytewatch")?, LONGEST_NAME)?;
    if line.get("format").and_then(Value::count) != Some(FORMAT) {
        return Some(Err(version));
    }
    let hides_system_ports = line.get("hides_system_ports") == Some(&Value::Bool(true));
    Some(Ok(Hello { version, hides_system_ports }))
}

/// Turns measurements into lines.
#[derive(Default)]
pub struct Writer {
    programs: HashMap<(AppId, String), u64>,
    /// The open ports as they were sent last.
    ports: Option<String>,
}

impl Writer {
    pub fn line(&mut self, update: &Update) -> String {
        let Update { reading, seconds, notice } = update;
        let mut new = Vec::new();
        let forget = self.programs.len() > MAX_PROGRAMS;
        if forget {
            *self = Self::default();
        }
        let ports = reading.listeners.iter().map(|Listener { owner, address, port }| {
            let program = self.program(owner, &mut new);
            Value::List(vec![program, address.to_string().into(), u64::from(*port).into()])
        });
        let ports = Value::List(ports.collect());
        let apps = reading.apps.iter().filter(|usage| !usage.traffic.is_zero()).map(|usage| {
            let remote = usage.remote.map(|Remote { address, port, protocol }| {
                Value::List(vec![
                    address.to_string().into(),
                    u64::from(port).into(),
                    protocol.to_string().into(),
                ])
            });
            Value::List(vec![
                self.program(&usage.owner, &mut new),
                // Older readers treat non-list endpoints as missing.
                if remote.is_none() && !usage.udp_without_peer.is_zero() {
                    object([("udp_without_peer", traffic(usage.udp_without_peer))])
                } else {
                    remote.into()
                },
                usage.route.and_then(|route| name_of(&ROUTES, &route)).into(),
                traffic(usage.traffic),
                usage.quality.numbers().map(|numbers| numbers.to_vec()).into(),
            ])
        });
        let apps = Value::List(apps.collect());
        let sites = reading.sites.iter();
        let sites = sites.map(|(address, name)| vec![Value::from(address.to_string()), name.as_str().into()]);
        let mut fields = vec![
            ("seconds", (*seconds).into()),
            ("total", traffic(reading.total)),
            ("complete", reading.complete.into()),
            ("metered", reading.metered.into()),
            ("notice", notice.and_then(|notice| name_of(&NOTICES, &notice)).into()),
            ("programs", Value::List(new)),
            ("apps", apps),
            ("sites", Value::List(sites.map(Value::List).collect())),
        ];
        if forget {
            fields.push(("forget", true.into()));
        }
        let text = ports.to_string();
        if self.ports.as_ref() != Some(&text) {
            self.ports = Some(text);
            fields.push(("ports", ports));
        }
        Value::Object(fields.into_iter().map(|(name, value)| (name.to_owned(), value)).collect()).to_string()
    }

    /// The number of a program. New ones are added to those that are sent.
    fn program(&mut self, owner: &Owner, new: &mut Vec<Value>) -> Value {
        let key = (owner.app.clone(), owner.path.clone());
        let next = self.programs.len() as u64;
        let number = *self.programs.entry(key).or_insert_with(|| {
            let AppId { name, via } = &owner.app;
            new.push(Value::List(vec![name.as_str().into(), via.clone().into(), owner.path.as_str().into()]));
            next
        });
        number.into()
    }
}

/// Turns lines back into measurements.
#[derive(Default)]
pub struct Reader {
    programs: Vec<Arc<Owner>>,
    listeners: Vec<Listener>,
}

impl Reader {
    /// `None` when the line makes no sense.
    pub fn update(&mut self, line: &str) -> Option<Update> {
        const LONGEST: f64 = 3600.0;
        let line = parse(line.trim())?;
        let seconds = line.get("seconds")?.number().filter(|seconds| (0.0..=LONGEST).contains(seconds))?;
        if line.get("forget").is_some() {
            self.programs.clear();
        }
        for program in list(&line, "programs") {
            if self.programs.len() > 2 * MAX_PROGRAMS {
                return None;
            }
            self.programs.push(Arc::new(owner(program)?));
        }
        if let Some(ports) = line.get("ports") {
            let listener = |port: &Value| {
                let [program, address, port] = port.list() else { return None };
                let owner = Arc::clone(self.program(program)?);
                Some(Listener { owner, address: address.text()?.parse().ok()?, port: small(port)? })
            };
            self.listeners = ports.list().iter().take(MAX_ENTRIES).filter_map(listener).collect();
        }
        let flag = |name| line.get(name) == Some(&Value::Bool(true));
        let sites = list(&line, "sites").iter().filter_map(|site| {
            let [address, name] = site.list() else { return None };
            Some((address.text()?.parse().ok()?, clean_name(name.text()?)?))
        });
        let apps = list(&line, "apps").iter().take(MAX_ENTRIES);
        let reading = Reading {
            total: read_traffic(line.get("total")?)?,
            apps: apps.filter_map(|usage| self.usage(usage)).collect(),
            complete: flag("complete"),
            interfaces: Vec::new(),
            sites: sites.collect(),
            listeners: self.listeners.clone(),
            metered: flag("metered"),
        };
        let notice = line.get("notice").and_then(Value::text).and_then(|name| by_name(&NOTICES, name));
        Some(Update { reading, seconds, notice })
    }

    fn program(&self, number: &Value) -> Option<&Arc<Owner>> {
        self.programs.get(usize::try_from(number.count()?).ok()?)
    }

    fn usage(&self, usage: &Value) -> Option<Usage> {
        let [program, remote, route, traffic, quality] = usage.list() else { return None };
        let traffic = read_traffic(traffic)?;
        let udp_without_peer = remote
            .get("udp_without_peer")
            .and_then(read_traffic)
            .filter(|part| part.rx <= traffic.rx && part.tx <= traffic.tx)
            .unwrap_or_default();
        let remote = match remote.list() {
            [address, port, protocol] => Some(Remote {
                address: address.text()?.parse().ok()?,
                port: small(port)?,
                protocol: match protocol.text()? {
                    "TCP" => Protocol::Tcp,
                    "UDP" => Protocol::Udp,
                    _ => return None,
                },
            }),
            _ => None,
        };
        let numbers: Vec<f64> = quality.list().iter().filter_map(Value::number).collect();
        Some(Usage {
            udp_without_peer,
            owner: Arc::clone(self.program(program)?),
            remote,
            route: route.text().and_then(|name| by_name(&ROUTES, name)),
            traffic,
            quality: numbers.try_into().ok().and_then(Quality::from_numbers).unwrap_or_default(),
        })
    }
}

fn list<'a>(line: &'a Value, name: &str) -> &'a [Value] {
    line.get(name).map_or(&[], Value::list)
}

fn name_of<T: PartialEq>(names: &[(T, &'static str)], wanted: &T) -> Option<&'static str> {
    names.iter().find(|(value, _)| value == wanted).map(|(_, name)| *name)
}

fn by_name<T: Copy>(names: &[(T, &str)], wanted: &str) -> Option<T> {
    names.iter().find(|(_, name)| *name == wanted).map(|(value, _)| *value)
}

fn traffic(Traffic { rx, tx }: Traffic) -> Value {
    vec![rx, tx].into()
}

fn read_traffic(value: &Value) -> Option<Traffic> {
    /// More than any network moves between two measurements, so that sums never overflow.
    const MOST: u64 = 1 << 48;
    let [rx, tx] = value.list() else { return None };
    let bytes = |value: &Value| value.count().filter(|bytes| *bytes <= MOST);
    Some(Traffic { rx: bytes(rx)?, tx: bytes(tx)? })
}

fn small(value: &Value) -> Option<u16> {
    value.count()?.try_into().ok()
}

fn text(value: &Value, longest: usize) -> Option<String> {
    let mut text: String = value.text()?.chars().take(longest).collect();
    remove_control_characters(&mut text);
    Some(text)
}

fn owner(program: &Value) -> Option<Owner> {
    let [name, via, path] = program.list() else { return None };
    let via = via.list().iter().take(MAX_STARTERS).filter_map(|starter| text(starter, LONGEST_NAME));
    let app = AppId { name: text(name, LONGEST_NAME)?, via: via.collect() };
    Some(Owner { app, path: text(path, LONGEST_PATH)?, ..Owner::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(names: &[&str]) -> Update {
        let owner = |name: &str| {
            let app = AppId { name: name.into(), via: vec!["cron".into()] };
            Arc::new(Owner { app, path: format!("/bin/{name}"), ..Owner::default() })
        };
        let remote = Remote { address: [1, 1, 1, 1].into(), port: 443, protocol: Protocol::Tcp };
        let traffic = Traffic { rx: 3000, tx: 200 };
        let usage = |name: &&str| Usage {
            udp_without_peer: crate::model::Traffic::default(),
            owner: owner(name),
            remote: Some(remote),
            route: Some(Route::Cable),
            traffic,
            quality: Quality::new(0.02, 0.001, 5, traffic),
        };
        let mut apps: Vec<_> = names.iter().map(usage).collect();
        apps.push(Usage { owner: owner("idle"), ..Usage::default() });
        let reading = Reading {
            total: Traffic { rx: 9000, tx: 800 },
            apps,
            complete: true,
            sites: vec![([1, 1, 1, 1].into(), "one.example".into())],
            listeners: vec![Listener { owner: owner("sshd"), address: [0; 4].into(), port: 22 }],
            ..Reading::default()
        };
        Update { reading, seconds: 1.5, notice: Some(Notice::LinuxLimited) }
    }

    #[test]
    fn missing_peer_detail_is_optional_and_bounded_by_the_reported_bytes() {
        let (mut writer, mut reader) = (Writer::default(), Reader::default());
        let mut sent = update(&["call"]);
        sent.reading.apps[0].remote = None;
        for part in [Traffic::default(), Traffic { rx: 321, tx: 15 }, Traffic { rx: 9999, tx: 0 }] {
            sent.reading.apps[0].udp_without_peer = part;
            let got = reader.update(&writer.line(&sent)).unwrap();
            let row = &got.reading.apps[0];
            assert!(row.remote.is_none());
            assert_eq!(row.traffic, sent.reading.apps[0].traffic);
            assert_eq!(
                row.udp_without_peer,
                if part.rx > row.traffic.rx { Traffic::default() } else { part }
            );
        }
    }

    #[test]
    fn measurements_survive_the_way() {
        let (mut writer, mut reader) = (Writer::default(), Reader::default());
        for names in [["curl", "git"], ["git", "node"]] {
            let sent = update(&names);
            let line = writer.line(&sent);
            let got = reader.update(&line).unwrap();
            assert_eq!((got.seconds, got.notice), (1.5, Some(Notice::LinuxLimited)));
            let (sent, got) = (sent.reading, got.reading);
            assert_eq!((got.total, got.complete, got.metered), (sent.total, true, false));
            assert_eq!(got.sites, sent.sites);
            assert_eq!((got.listeners[0].port, &got.listeners[0].owner.app.name[..]), (22, "sshd"));
            assert_eq!(got.apps.len(), 2); // What did nothing is left out.
            for (got, sent) in got.apps.iter().zip(&sent.apps) {
                assert_eq!((&got.owner, got.remote), (&sent.owner, sent.remote));
                assert_eq!((got.route, got.traffic, got.quality), (sent.route, sent.traffic, sent.quality));
            }
        }
        // What is known already is not sent again.
        let line = writer.line(&update(&["git"]));
        assert!(!line.contains("sshd") && !line.contains("ports") && !line.contains("cron"), "{line}");
        assert_eq!(reader.update(&line).unwrap().reading.listeners.len(), 1);
    }

    #[test]
    fn both_sides_forget_together() {
        let (mut writer, mut reader) = (Writer::default(), Reader::default());
        let names: Vec<String> = (0..=MAX_PROGRAMS).map(|number| format!("p{number}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        reader.update(&writer.line(&update(&names))).unwrap();
        let reading = reader.update(&writer.line(&update(&["last"]))).unwrap().reading;
        assert_eq!((reader.programs.len(), &reading.apps[0].owner.app.name[..]), (2, "last"));
        assert_eq!(reading.listeners[0].owner.app.name, "sshd");
    }

    #[test]
    fn the_first_line_is_recognised() {
        let hello = read_hello(&hello(true)).unwrap().unwrap();
        assert_eq!((hello.version.as_str(), hello.hides_system_ports), (env!("CARGO_PKG_VERSION"), true));
        for noise in ["", "Welcome to Ubuntu", "{}", "{\"a\":1}", "[1]"] {
            assert_eq!(read_hello(noise), None);
        }
        assert_eq!(read_hello(r#"{"bytewatch":"9.0.0","format":2}"#), Some(Err("9.0.0".into())));
    }

    #[test]
    fn bad_lines_do_no_harm() {
        let mut reader = Reader::default();
        for bad in ["", "{}", r#"{"seconds":-1,"total":[1,1]}"#, r#"{"seconds":1,"total":[1]}"#] {
            assert!(reader.update(bad).is_none(), "{bad}");
        }
        assert!(reader.update(r#"{"seconds":1,"total":[1e300,1]}"#).is_none());
        let line = r#"{"seconds":1,"total":[5,5],"notice":"new","programs":[["a\u001b[2J",[],"/a"]],
            "apps":[[7,null,null,[1,1],null],[0,["x",1,"TCP"],null,[1,1],null],
            [0,null,"tunnel",[2,1],[1,-1,0,0,0]]],"sites":[["1.1.1.1","a b"]],"ports":[[0,"::",70000]]}"#;
        let Update { reading, notice, .. } = reader.update(&line.replace('\n', "")).unwrap();
        assert_eq!((notice, reading.sites.len(), reading.listeners.len()), (None, 0, 0));
        assert_eq!((reading.apps.len(), reading.apps[0].quality), (1, Quality::default()));
        assert_eq!(reading.apps[0].owner.app.name, "a\u{fffd}[2J");
    }
}

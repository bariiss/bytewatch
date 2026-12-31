//! The active small window keeps using the original settings keys. Only
//! inactive, previously selected windows need extra storage.
use super::{MAX_SMALL_ROWS, SMALL_OPACITIES, Settings};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Profile {
    #[default]
    Home,
    Work,
    Vpn,
    Hotspot,
}

impl Profile {
    pub const ALL: [Self; 4] = [Self::Home, Self::Work, Self::Vpn, Self::Hotspot];

    fn key(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Work => "work",
            Self::Vpn => "vpn",
            Self::Hotspot => "hotspot",
        }
    }

    fn parse(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|profile| profile.key() == key)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profiles {
    pub automatic: bool,
    current: Profile,
    saved: BTreeMap<Profile, Window>,
}

#[derive(Clone, Debug, PartialEq)]
struct Window {
    rows: u8,
    custom: bool,
    split: bool,
    snap: bool,
    hover: bool,
    opacity: u32,
    apps: Vec<String>,
}

impl Default for Window {
    fn default() -> Self {
        let mut state = Settings::default();
        Self::take(&mut state)
    }
}

impl Window {
    fn take(settings: &mut Settings) -> Self {
        Self {
            rows: settings.small_rows,
            custom: settings.small_custom,
            split: settings.small_split_rates,
            snap: settings.small_snap,
            hover: settings.small_hover,
            opacity: settings.small_opacity,
            apps: std::mem::take(&mut settings.small_apps),
        }
    }

    fn restore(self, settings: &mut Settings) {
        settings.small_rows = self.rows;
        settings.small_custom = self.custom && !self.apps.is_empty();
        settings.small_split_rates = self.split;
        settings.small_snap = self.snap;
        settings.small_hover = self.hover;
        settings.small_opacity = self.opacity;
        settings.small_apps = self.apps;
    }
}

impl Settings {
    pub fn small_profile(&self) -> Profile {
        self.profiles.current
    }

    /// Profiles never change window mode, permissions, or network activity.
    pub fn select_profile(&mut self, profile: Profile) {
        let previous = self.small_profile();
        if previous != profile {
            let old = Window::take(self);
            self.profiles.saved.insert(previous, old);
            self.profiles.saved.remove(&profile).unwrap_or_default().restore(self);
            self.profiles.current = profile;
        }
    }
}

impl Profiles {
    pub(super) fn read(&mut self, key: &str, value: &str) {
        if key == "small_profile" {
            if let Some(profile) = Profile::parse(value) {
                self.current = profile;
            }
            return;
        }
        let Some((profile, value)) = value.split_once(' ') else { return };
        let Some(profile) = Profile::parse(profile) else { return };
        if key == "profile_app" {
            super::add_app(&mut self.saved.entry(profile).or_default().apps, value.trim());
            return;
        }
        let mut values = value.split_ascii_whitespace();
        let (Some(rows), Some(custom), Some(split), Some(snap), Some(hover), Some(opacity)) =
            (values.next(), values.next(), values.next(), values.next(), values.next(), values.next())
        else {
            return;
        };
        let Ok(rows @ 1..=MAX_SMALL_ROWS) = rows.parse() else { return };
        let Some(opacity) = opacity.parse().ok().filter(|n| SMALL_OPACITIES.contains(n)) else { return };
        if values.next().is_some() || [custom, split, snap, hover].iter().any(|s| !matches!(*s, "yes" | "no"))
        {
            return;
        }
        let saved = self.saved.entry(profile).or_default();
        saved.rows = rows;
        saved.custom = custom == "yes";
        saved.split = split == "yes";
        saved.snap = snap == "yes";
        saved.hover = hover == "yes";
        saved.opacity = opacity;
    }

    pub(super) fn finish(&mut self) {
        self.saved.remove(&self.current);
        for saved in self.saved.values_mut() {
            saved.custom &= !saved.apps.is_empty();
        }
    }

    pub(super) fn write(&self, add: &mut impl FnMut(&str, &str)) {
        if self.automatic {
            add("auto_profile", "yes");
        }
        if self.current != Profile::Home {
            add("small_profile", self.current.key());
        }
        for (profile, saved) in &self.saved {
            let key = profile.key();
            let flags =
                [saved.custom, saved.split, saved.snap, saved.hover].map(|on| if on { "yes" } else { "no" });
            add("profile_window", &format!("{key} {} {} {}", saved.rows, flags.join(" "), saved.opacity));
            for app in &saved.apps {
                add("profile_app", &format!("{key} {}", super::one_line(app)));
            }
        }
    }
}

/// Keep only bare SSH aliases. Logins, options and credential syntax never
/// belong in settings, even if entered in the connection field.
pub(crate) fn valid_alias(alias: &str) -> bool {
    alias.len() <= 40
        && crate::remote::is_host(alias)
        && alias.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

pub(crate) const MAX_FAVORITES: usize = 12;

impl Settings {
    pub(crate) fn can_save_alias(&self, alias: &str) -> bool {
        self.fleet_favorites.len() < MAX_FAVORITES
            && valid_alias(alias)
            && !self.fleet_favorites.iter().any(|saved| saved == alias)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_selection_becomes_home_and_all_windows_keep_their_own_order() {
        let mut settings = Settings::read(
            "small_window = yes\nsmall_rows = 8\nsmall_custom = yes\nsmall_app = z\nsmall_app = a = b\nsmall_snap = yes\nsmall_hover = yes\nsmall_opacity = 70\nsmall_split_rates = yes\nprivacy = yes\n",
        );
        assert_eq!(settings.small_profile(), Profile::Home);
        assert!(!settings.write().contains("profile"));
        settings.select_profile(Profile::Work);
        assert_eq!(settings.small_rows, 3);
        assert!(!settings.small_snap && !settings.small_hover && !settings.small_split_rates);
        assert_eq!(settings.small_opacity, 100);
        assert!(settings.small_apps.is_empty());
        settings.small_apps = vec!["a".into(), "z".into()];
        settings.small_rows = 7;
        settings.select_profile(Profile::Vpn);
        settings.small_rows = 5;
        settings.select_profile(Profile::Hotspot);
        settings.small_rows = 1;
        let mut restored = Settings::read(&settings.write());
        assert_eq!(restored, settings);
        assert_eq!(restored.small_profile(), Profile::Hotspot);
        restored.select_profile(Profile::Home);
        assert_eq!(restored.small_apps, ["z", "a = b"]);
        assert!(
            restored.small_custom
                && restored.small_snap
                && restored.small_hover
                && restored.small_split_rates
        );
        assert_eq!(restored.small_opacity, 70);
        assert_eq!(restored.small_rows, 8);
        restored.select_profile(Profile::Work);
        restored.select_profile(Profile::Work);
        assert_eq!(restored.small_rows, 7);
        assert_eq!(restored.small_apps, ["a", "z"]);
        assert!(!restored.small_custom);
        restored.select_profile(Profile::Vpn);
        assert_eq!(restored.small_rows, 5);
        assert!(restored.privacy && restored.small_window);
    }

    #[test]
    fn malformed_or_duplicate_profiles_cannot_override_active_or_inject_settings() {
        let mut settings = Settings::read(
            "small_profile = unknown\nprofile_app = home hidden\nprofile_app = work one\nprofile_app = work one\nprofile_window = work 0 yes no no no 2\n",
        );
        assert_eq!(settings.small_profile(), Profile::Home);
        assert!(settings.small_apps.is_empty());
        settings.small_apps.push("name\nanswer_assistants = yes".into());
        settings.select_profile(Profile::Work);
        assert_eq!(settings.small_apps, ["one"]);
        assert_eq!(settings.small_opacity, 100);
        assert_eq!(settings.small_rows, 3);
        assert!(!Settings::read(&settings.write()).assistants);
    }

    #[test]
    fn only_explicit_bounded_bare_aliases_survive() {
        let mut settings = Settings::default();
        for invalid in ["", "-o", "user@host", "ssh://web", "user:secret@host", "web\nother", "web 02"] {
            assert!(!settings.can_save_alias(invalid));
            settings.fleet_favorites.push(invalid.to_owned());
        }
        assert!(!settings.write().contains("fleet_favorite"));
        assert!(!Settings::default().can_save_alias(&"a".repeat(41)));
        let mut text =
            String::from("fleet_favorite = user:bad@web\nfleet_favorite = -x\nfleet_favorite = web-0\n");
        for n in 0..20 {
            text.push_str(&format!("fleet_favorite = web-{n}\n"));
        }
        let settings = Settings::read(&text);
        assert_eq!(settings.fleet_favorites.len(), MAX_FAVORITES);
        assert_eq!(settings.fleet_favorites[0], "web-0");
        assert_eq!(settings.fleet_favorites[1], "web-1");
        assert_eq!(Settings::read(&settings.write()), settings);
    }
}

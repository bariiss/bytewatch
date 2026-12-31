//! The order is a permutation, including temporarily hidden sections.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Section {
    Traffic,
    Quality,
    Vpn,
    Today,
    Apps,
    Limit,
    Ip,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PanelOrder([Section; 7]);

use Section::*;
const SECTIONS: [(Section, &str); 7] = [
    (Traffic, "traffic"),
    (Quality, "quality"),
    (Vpn, "vpn"),
    (Today, "today"),
    (Apps, "apps"),
    (Limit, "limit"),
    (Ip, "ip"),
];

impl Default for PanelOrder {
    fn default() -> Self {
        Self(SECTIONS.map(|(section, _)| section))
    }
}

impl PanelOrder {
    pub fn sections(&self) -> &[Section] {
        &self.0
    }

    pub fn shift(&mut self, section: Section, down: bool) {
        if let Some(index) = self.0.iter().position(|s| *s == section)
            && let Some(other) = index.checked_add_signed(if down { 1 } else { -1 })
            && other < self.0.len()
        {
            self.0.swap(index, other);
        }
    }

    pub(super) fn read(value: &str) -> Self {
        let mut order = Self::default();
        let mut next = 0;
        for key in value.split(',') {
            if let Some(&(section, _)) = SECTIONS.iter().find(|(_, name)| *name == key.trim())
                && let Some(index) = order.0[next..].iter().position(|s| *s == section)
            {
                order.0[next..=next + index].rotate_right(1);
                next += 1;
            }
        }
        order
    }

    pub(super) fn write(&self) -> String {
        self.0.map(|s| SECTIONS.iter().find(|(item, _)| *item == s).expect("known menu section").1).join(",")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    #[test]
    fn ignores_unknown_and_duplicate_sections_and_preserves_hidden_positions() {
        let mut saved = Settings::read("panel_quality = no\npanel_order = ip, future, ip, apps");
        assert!(!saved.panel_vpn);
        assert_eq!(saved.panel_order.sections(), &[Ip, Apps, Traffic, Quality, Vpn, Today, Limit]);
        saved.panel_order.shift(Ip, false);
        saved.panel_order.shift(Limit, true);
        saved.panel_order.shift(Vpn, false);
        assert_eq!(saved.panel_order.sections(), &[Ip, Apps, Traffic, Vpn, Quality, Today, Limit]);
        saved.panel_vpn = true;
        assert_eq!(Settings::read(&saved.write()), saved);
    }
}

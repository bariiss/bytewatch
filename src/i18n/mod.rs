//! The languages of the window.
//!
//! Every language fills in the same structure, so a missing text does not
//! compile. Variable parts are numbered `{0}`, `{1}`, and so on. Texts are
//! written so that no language needs plural forms.
//!
//! The command line stays in English, because scripts read it.

mod ar;
mod bn;
mod de;
mod en;
mod es;
mod fr;
mod hi;
mod id;
mod ja;
mod mr;
mod pt;
mod ru;
mod tr;
mod ur;
mod vi;
mod zh;

pub use en::TEXTS as ENGLISH;

use crate::units::Format;

/// The fifteen most spoken languages that have a written standard of their own,
/// and Turkish, the language of the author.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    English,
    Chinese,
    Hindi,
    Spanish,
    Arabic,
    French,
    Bengali,
    Portuguese,
    Russian,
    Indonesian,
    Urdu,
    German,
    Japanese,
    Marathi,
    Vietnamese,
    Turkish,
}

impl Language {
    /// By number of speakers.
    pub const ALL: [Self; 16] = [
        Self::English,
        Self::Chinese,
        Self::Hindi,
        Self::Spanish,
        Self::Arabic,
        Self::French,
        Self::Bengali,
        Self::Portuguese,
        Self::Russian,
        Self::Indonesian,
        Self::Urdu,
        Self::German,
        Self::Japanese,
        Self::Marathi,
        Self::Vietnamese,
        Self::Turkish,
    ];

    /// Code, the country whose flag stands for it, its own name.
    fn facts(self) -> (&'static str, [u8; 2], &'static str) {
        match self {
            Self::English => ("en", *b"US", "English"),
            Self::Chinese => ("zh", *b"CN", "简体中文"),
            Self::Hindi => ("hi", *b"IN", "हिन्दी"),
            Self::Spanish => ("es", *b"ES", "Español"),
            Self::Arabic => ("ar", *b"SA", "العربية"),
            Self::French => ("fr", *b"FR", "Français"),
            Self::Bengali => ("bn", *b"BD", "বাংলা"),
            Self::Portuguese => ("pt", *b"BR", "Português"),
            Self::Russian => ("ru", *b"RU", "Русский"),
            Self::Indonesian => ("id", *b"ID", "Bahasa Indonesia"),
            Self::Urdu => ("ur", *b"PK", "اردو"),
            Self::German => ("de", *b"DE", "Deutsch"),
            Self::Japanese => ("ja", *b"JP", "日本語"),
            Self::Marathi => ("mr", *b"IN", "मराठी"),
            Self::Vietnamese => ("vi", *b"VN", "Tiếng Việt"),
            Self::Turkish => ("tr", *b"TR", "Türkçe"),
        }
    }

    pub fn code(self) -> &'static str {
        self.facts().0
    }

    pub fn flag(self) -> [u8; 2] {
        self.facts().1
    }

    /// What its speakers call it.
    pub fn name(self) -> &'static str {
        self.facts().2
    }

    /// Written from right to left. The whole window is mirrored then.
    pub fn is_rtl(self) -> bool {
        matches!(self, Self::Arabic | Self::Urdu)
    }

    pub fn texts(self) -> &'static Texts {
        match self {
            Self::English => &en::TEXTS,
            Self::Chinese => &zh::TEXTS,
            Self::Hindi => &hi::TEXTS,
            Self::Spanish => &es::TEXTS,
            Self::Arabic => &ar::TEXTS,
            Self::French => &fr::TEXTS,
            Self::Bengali => &bn::TEXTS,
            Self::Portuguese => &pt::TEXTS,
            Self::Russian => &ru::TEXTS,
            Self::Indonesian => &id::TEXTS,
            Self::Urdu => &ur::TEXTS,
            Self::German => &de::TEXTS,
            Self::Japanese => &ja::TEXTS,
            Self::Marathi => &mr::TEXTS,
            Self::Vietnamese => &vi::TEXTS,
            Self::Turkish => &tr::TEXTS,
        }
    }

    /// Understands names such as "tr", "pt-BR", "zh_CN.UTF-8" and "in" (an old
    /// code for Indonesian).
    pub fn by_code(name: &str) -> Option<Self> {
        let code = name.split(['-', '_', '.', '@']).next()?.to_ascii_lowercase();
        let code = if code == "in" { "id" } else { code.as_str() };
        Self::ALL.into_iter().find(|language| language.code() == code)
    }

    /// The first language of the user that we speak, or else English.
    pub fn best(wanted: &[String]) -> Self {
        wanted.iter().find_map(|name| Self::by_code(name)).unwrap_or(Self::English)
    }
}

/// Keeps the order of the letters and signs in `text`, such as "2 MB", when
/// the text around it runs from right to left.
///
/// Windows shows the newer characters for this, FSI and PDI, as boxes.
pub fn isolate(text: &str) -> String {
    const LEFT_TO_RIGHT: char = '\u{202a}';
    const END: char = '\u{202c}';
    /// Invisible letter that keeps a comma next to it in the outer direction.
    const RTL_MARK: char = '\u{200f}';
    if has_rtl(text) { text.into() } else { format!("{RTL_MARK}{LEFT_TO_RIGHT}{text}{END}{RTL_MARK}") }
}

fn has_rtl(text: &str) -> bool {
    text.chars().any(|c| ('\u{590}'..='\u{8ff}').contains(&c))
}

/// Puts values into the gaps of a text.
pub fn fill(text: &str, values: &[&str]) -> String {
    let rtl = has_rtl(text);
    let mut parts = text.split('{');
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (index, rest) = part.split_once('}').unwrap_or(("", part));
        let value = index.parse::<usize>().ok().and_then(|index| values.get(index)).unwrap_or(&"");
        if rtl {
            out.push_str(&isolate(value));
        } else {
            out.push_str(value);
        }
        out.push_str(rest);
    }
    out
}

/// Declares `Texts` with a way to look at every text, which the tests need.
macro_rules! texts {
    ($($(#[$note:meta])* $name:ident,)*) => {
        /// Everything the window says.
        #[derive(Debug)]
        pub struct Texts {
            pub units: Format,
            $($(#[$note])* pub $name: &'static str,)*
        }

        impl Texts {
            /// Name and value of each text.
            pub fn all(&self) -> Vec<(&'static str, &'static str)> {
                vec![$((stringify!($name), self.$name)),*]
            }
        }
    };
}

texts! {
    traffic,
    quality,
    health,
    health_diagnosis,
    health_unobserved,
    health_score,
    health_partial,
    health_coverage,
    health_wait,
    health_reachable,
    health_local,
    health_external,
    health_graph,
    health_peak,
    health_compare,
    health_direct,

    // Column titles, which have to be short.
    app,
    download,
    upload,
    session_total,
    latency,
    varies_by,
    sent_again,
    connected_to,
    address,
    last_minutes,

    downloaded,
    uploaded,
    good,
    fair,
    poor,
    connection_quality,
    latency_varies,
    lost_and_resent,
    back_to_apps,
    back_to_selection,
    return_to_live,
    clear_search_hint,
    expand_app,
    collapse_app,
    search_apps,
    search_connections,
    inspector,
    site_name,
    network_name,
    country_name,
    last_route,
    first_seen,
    last_seen,
    unknown_value,
    observed_here,
    paused_sample,

    measuring,
    waiting_for_tcp,
    paused,
    minutes_ago,
    seconds_ago,
    now,
    no_traffic,

    /// Protocol and number.
    port,
    insights,
    saved_filters,
    no_country,
    no_asn,
    last_five,
    daily_average,
    in_background,
    map_focus,
    playback,
    by_app,
    new_asn,
    flow_motion,
    map_buffer,
    map_buffer_help,
    smart_alerts,
    smart_alerts_help,
    hour_outages,
    panel_pins,
    previous_five,
    unknown_address,
    peer_unavailable,
    peer_help,
    udp_peer_help,
    local_network,
    unattributed,
    /// Follows the name of an app that was found through a connection.
    to,
    via,

    no_traffic_yet,
    no_traffic_help,
    nothing_matches,
    nothing_matches_help,
    help_traffic,
    help_quality,
    app_count,
    connection_count,
    some_of,
    show_site_names,

    tagline,
    version,
    made_by,
    license,

    mac_totals_only,
    windows_needs_admin,
    windows_totals_only,
    linux_limited,
    restart_as_admin,

    using_network_now,
    nothing_uses_network,
    open,
    about,
    on_github,
    hide,
    quit,
    edit,
    paste,
    find,
    window,
    minimize,
    close,

    settings,
    done,
    general,
    cancel,
    confirm,
    lost_history,
    save_error,
    retry,
    upgrade_now,
    upgrade_done,
    upgrade_failed,
    measurement,
    data_limit,
    language,
    same_as_system,
    appearance,
    system,
    light,
    dark,
    text_size,
    normal,
    large,
    larger,
    open_at_login,
    when_window_closes,
    start_in_background,
    start_background_help,
    keep_running,
    quit_app,
    menu_bar_speeds,
    menu_bar_chart,
    quick_panel,
    panel_today,
    panel_reveal_ip,
    panel_top,
    panel_details,
    small_snap,
    small_auto_hide,
    small_auto_hide_help,
    small_hover,
    small_opacity,
    update_every,
    update_every_help,
    seconds,
    chart_shows,
    minutes,
    speed_unit,
    site_names,
    site_names_help,
    use_data_limit,
    quota_forecast,
    quota_pace,
    quota_projection,
    quota_eta,
    quota_wait,
    quota_top,
    quota_hours,
    quota_days,
    data_limit_help,
    limit,
    renews,
    never,
    daily,
    monthly,
    on_day,
    used_so_far,
    /// Amount used and the limit.
    used_of,
    renews_on,
    /// The app that used the most.
    mostly,
    limit_near,
    limit_reached,
    reset_totals,
    restore_defaults,

    alerts,
    mute_hour,
    mute_today,
    mute_indefinitely,
    unmute,
    quiet_calls,
    quiet_nights,
    muted_apps,
    muted_apps_help,
    alert_new_apps,
    alert_new_apps_help,
    alert_long_uploads,
    alert_long_uploads_help,
    alert_heavy_use,
    off,
    transfer_alert,
    transfer_help,
    transfer_both,
    app_limits,
    app_limits_help,
    notifications_off,
    set_daily_limit,
    /// Amount used and the limit.
    used_today,

    // An app, and an amount of data.
    new_app,
    long_upload,
    heavy_use,
    app_limit_reached,

    small_window,
    auto_profile,
    auto_profile_help,
    profile_network,
    profile_network_help,
    small_profile,
    profile_home,
    profile_work,
    profile_hotspot,
    fleet_save,
    fleet_favorites,
    small_selected,
    small_search,
    small_busiest,
    small_pin_selected,
    small_ping,
    small_rates_only,
    pick_apps,

    // What slows the connection down. An app, the latency before and now.
    nothing_slow,
    app_fills_upload,
    app_fills_download,
    upload_full,
    download_full,
    slow_elsewhere,
    data_lost,

    // Programs that wait for connections.
    ports,
    fleet,
    fleet_connect,
    fleet_help,
    workloads,
    workloads_help,
    container,
    monitor_limited,
    monitor_failed,
    processes,
    processes_help,
    pause_processes,
    port_number,
    reachable_from,
    this_computer,
    your_network,
    /// Below the number of such ports.
    open_to_network,
    open_to_computer,
    help_ports,
    help_ports_mac,
    search_ports,
    port_count,
    no_ports,
    no_ports_help,

    // The ways to the network.
    vpn,
    wifi,
    cable,
    mobile_data,

    count_on,
    all_networks,
    metered_networks,
    metered_help,
    not_counting,
    apps,
    countries,
    networks,
    country_count,
    network_count,
    share,
    help_destinations,
    help_countries,
    /// The two ways to show the countries view.
    chart,
    map,
    paths,
    flow_map,
    flow_live,
    flow_clear,
    flow_resume,
    group_help,
    flow_help,
    flow_fiber,
    flow_trace,
    trace_help,
    trace_gap,
    trace_partial,
    trace_blocked,

    pick_origin,
    map_pin,
    remove_pin,
    pick_origin_help,
    flow_exit,
    alert_new_ports,
    alert_new_ports_help,
    vpn_apps,
    vpn_apps_help,
    alert_outside_vpn,
    new_port,
    outside_vpn,

    // Programs that can ask Bytewatch.
    assistants,
    assistants_answer,
    assistants_help,
    connect_assistant,
    connect_assistant_help,
    show_steps,

    // Who made a program.
    signed_by,
    from_package,
    not_signed,
    not_packaged,
    changed_since_signed,
    script_of,

    not_encrypted,
    last_record,
    battery_interval,
    screen_sharing,
    copy_anonymous,
    top_programs,

    /// The app with the call, and a sentence that says why.
    call_suffers,
    call_fine,
    alert_calls,
    alert_calls_help,
    alert_new_countries,
    alert_new_countries_help,
    /// An app and a country.
    new_country,

    /// In the menu bar of the Mac.
    copy,
    copy_address,
    copy_site,
    copy_name,
    copy_path,
    show_connections,
    show_in_folder,
    show_apps,
    new_versions,
    new_versions_help,
    auto_update,
    auto_update_help,
    upgrading,
    check_new_versions,
    checking,
    newest_version,
    no_answer,
    version_available,
    copy_command,
    copy_error,
    copied,
    open_download,
    connection_lost,
    over_ssh,

    history_save,
    history_saving,
    history_saved,
    history_cancelled,
    history_exists,
    history_failed,
    history_matched,
    history_days,
    history_today,
    history_week,
    history_pick_hour,
    travel,
    travel_help,
    travel_minutes,
    travel_summary,
    travel_others,
    travel_clear,
    travel_delete,
    travel_error,
    history_help,
    events,
    history,
    my_ip,
    net_interface,
    gateway,
    packet_loss,
    test_connection,
    test_speed,
    test_speed_help,
    speed_idle,
    speed_loaded,
    speed_previous,
    test_connection_help,
    network_help,
    public_ip,
    check_ip,
    refresh_ip,
    local_ip,
    not_checked,
    ip_failed,
    ip_help,
    search_settings,
    ip_auto,
    ip_auto_help,
    ip_stale,
    ip_changed,
    behavior,
    behavior_help,
    /// App, amount uploaded in a minute, and usual amount.
    unusual_upload,
    /// App and hour.
    unusual_hour,
    /// App and network.
    new_network,
    /// App and port number.
    wider_port,

    no_latency,
    selected_range,
    active_only,
    show_all_apps,
    pin_app,
    unpin_app,
    coverage,
    coverage_help,
    last_sample,
    no_events,
    reconnected,
    clear_events,
    event_period,
    event_type,
    event_all,
    event_today,
    event_week,
    event_empty,
    event_metered,
    event_unmetered,
    event_vpn,
    outage_watch,
    outage_help,
    outage_day,
    outage_down,
    outage_up,
    outage_dns,
    outage_dns_failed,
    outage_dns_up,
    outage_vpn_on,
    outage_vpn_off,
    privacy,
    privacy_help,
    privacy_hidden,
    keep_events,
    keep_events_help,
    events_error,
    commands,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_translation_has_the_same_gaps() {
        let gaps = |text: &str| {
            let mut gaps: Vec<_> =
                text.match_indices('{').map(|(at, _)| text[at..at + 3].to_owned()).collect();
            gaps.sort();
            gaps
        };
        for language in Language::ALL {
            for ((name, text), (_, english)) in language.texts().all().into_iter().zip(ENGLISH.all()) {
                assert!(!text.trim().is_empty() && text.trim() == text, "{language:?} {name}");
                assert_eq!(gaps(text), gaps(english), "{language:?} {name}: {text}");
            }
        }
    }

    #[test]
    fn the_country_view_labels_are_translated() {
        for language in Language::ALL {
            let texts = language.texts();
            for (name, text) in
                [("chart", texts.chart), ("map", texts.map), ("help_countries", texts.help_countries)]
            {
                assert!(!text.trim().is_empty(), "{language:?} {name}");
                if language != Language::English {
                    let english = ENGLISH.all().into_iter().find(|(key, _)| *key == name).unwrap().1;
                    assert_ne!(text, english, "{language:?} {name} was left in English");
                }
            }
        }
    }

    #[test]
    fn languages_are_found_by_code() {
        for language in Language::ALL {
            assert_eq!(Language::by_code(language.code()), Some(language));
        }
        assert_eq!(Language::by_code("zh_CN.UTF-8"), Some(Language::Chinese));
        assert_eq!(Language::by_code("pt-BR"), Some(Language::Portuguese));
        assert_eq!(Language::by_code("C.UTF-8"), None);
        let wanted = ["sv-SE", "tr-TR", "en-US"].map(str::to_owned);
        assert_eq!(Language::best(&wanted), Language::Turkish);
        assert_eq!(Language::best(&[]), Language::English);
    }

    #[test]
    fn fills_gaps_in_any_order() {
        assert_eq!(fill("{1} of {0}!", &["a", "b"]), "b of a!");
        assert_eq!(fill("no gap", &["a"]), "no gap");
        assert_eq!(fill("{7}{", &[]), "");
    }
}

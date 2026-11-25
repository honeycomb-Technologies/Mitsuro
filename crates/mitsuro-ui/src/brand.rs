//! Canonical Mitsuro brand mark and crisp UI icons for Rune.

use rune::Icon;

/// Mitsuro's canonical point-up rounded hexagonal cell mark (matching the iOS/Android
/// brand vector path with the 30-degree point-up rotation).
pub static MITSURO_HEX_MARK: Icon = Icon {
    name: "mitsuro-hex-mark",
    view: 1024.0,
    body: r#"<path d="M365 132h294c47 0 76 17 99 58l151 269c20 36 20 70 0 106L758 834c-23 41-52 58-99 58H365c-47 0-76-17-99-58L115 565c-20-36-20-70 0-106l151-269c23-41 52-58 99-58Z" transform="translate(512 512) rotate(30) scale(0.88) translate(-512 -512)" fill="none" stroke="currentColor" stroke-width="64" stroke-linejoin="round"/>"#,
};

pub static ICON_FOLDER: Icon = Icon {
    name: "mitsuro-folder",
    view: 16.0,
    body: r#"<path d="M2 4.5C2 3.67 2.67 3 3.5 3h3.09c.4 0 .78.16 1.06.44l.91.91c.28.28.66.44 1.06.44H12.5c.83 0 1.5.67 1.5 1.5v5.21c0 .83-.67 1.5-1.5 1.5h-9C2.67 13 2 12.33 2 11.5v-7Z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/>"#,
};

pub static ICON_SYSTEM: Icon = Icon {
    name: "mitsuro-system",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.25" fill="none" stroke="currentColor" stroke-width="1.35"/><circle cx="8" cy="8" r="1.6" fill="currentColor"/>"#,
};

pub static ICON_THREAD: Icon = Icon {
    name: "mitsuro-thread",
    view: 16.0,
    body: r#"<path d="M3 4.25C3 3.56 3.56 3 4.25 3h7.5C12.44 3 13 3.56 13 4.25v5.5c0 .69-.56 1.25-1.25 1.25H6.6L4 13v-2H4.25C3.56 11 3 10.44 3 9.75v-5.5Z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/>"#,
};

pub static ICON_PLUS: Icon = Icon {
    name: "mitsuro-plus",
    view: 16.0,
    body: r#"<path d="M8 3.25v9.5M3.25 8h9.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};

pub static ICON_SEND: Icon = Icon {
    name: "mitsuro-send",
    view: 16.0,
    body: r#"<path d="M8 12.5v-9M4.25 7.25 8 3.5l3.75 3.75" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_STOP: Icon = Icon {
    name: "mitsuro-stop",
    view: 16.0,
    body: r#"<rect x="4.5" y="4.5" width="7" height="7" rx="1.5" fill="currentColor"/>"#,
};

pub static ICON_TASKS: Icon = Icon {
    name: "mitsuro-tasks",
    view: 16.0,
    body: r#"<path d="M3 4.5h2M7 4.5h6M3 8h2M7 8h6M3 11.5h2M7 11.5h6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

pub static ICON_CLOCK: Icon = Icon {
    name: "mitsuro-clock",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.5" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M8 5v3.2l2.1 1.4" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_SHIELD: Icon = Icon {
    name: "mitsuro-shield",
    view: 16.0,
    body: r#"<path d="M8 2.25 12.75 4.2v3.4c0 2.9-1.95 5.15-4.75 6.15-2.8-1-4.75-3.25-4.75-6.15V4.2L8 2.25Z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/>"#,
};

pub static ICON_THEME: Icon = Icon {
    name: "mitsuro-theme",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.25" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M8 2.75A5.25 5.25 0 0 1 8 13.25Z" fill="currentColor"/>"#,
};

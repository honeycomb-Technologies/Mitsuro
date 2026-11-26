//! Canonical Mitsuro brand mark and crisp UI icons for Rune.

use rune::Icon;

/// Mitsuro's official solid flat rounded point-up cell mark (`assets/branding/mitsuro/mitsuro-cell-flat.svg`).
pub static MITSURO_HEX_MARK: Icon = Icon {
    name: "mitsuro-cell-flat",
    view: 1024.0,
    body: r#"<path fill="currentColor" transform="translate(512 512) rotate(30) scale(0.88) translate(-512 -512)" d="M365 132h294c47 0 76 17 99 58l151 269c20 36 20 70 0 106L758 834c-23 41-52 58-99 58H365c-47 0-76-17-99-58L115 565c-20-36-20-70 0-106l151-269c23-41 52-58 99-58Z"/>"#,
};

pub static ICON_CHEVRON_RIGHT: Icon = Icon {
    name: "mitsuro-chevron-right",
    view: 16.0,
    body: r#"<path d="M6.2 4.2 10 8l-3.8 3.8" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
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
    body: r#"<path d="M8 3.25v9.5M3.25 8h9.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
};

pub static ICON_SEND: Icon = Icon {
    name: "mitsuro-send",
    view: 16.0,
    body: r#"<path d="M8 12.5v-9M4.25 7.25 8 3.5l3.75 3.75" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_STOP: Icon = Icon {
    name: "mitsuro-stop",
    view: 16.0,
    body: r#"<rect x="4.5" y="4.5" width="7" height="7" rx="1.5" fill="currentColor"/>"#,
};

pub static ICON_TASKS: Icon = Icon {
    name: "mitsuro-tasks",
    view: 16.0,
    body: r#"<path d="M3 4.5h2M7 4.5h6M3 8h2M7 8h6M3 11.5h2M7 11.5h6" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round"/>"#,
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

pub static ICON_SETTINGS: Icon = Icon {
    name: "mitsuro-settings",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="2.2" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M8 2.2v1.4M8 12.4v1.4M2.2 8h1.4M12.4 8h1.4M3.9 3.9l1 1M11.1 11.1l1 1M12.1 3.9l-1 1M4.9 11.1l-1 1" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static ICON_MODEL: Icon = Icon {
    name: "mitsuro-model",
    view: 16.0,
    body: r#"<rect x="3.2" y="3.2" width="9.6" height="9.6" rx="2.2" fill="none" stroke="currentColor" stroke-width="1.35"/><circle cx="8" cy="8" r="1.8" fill="currentColor"/>"#,
};

pub static ICON_BRAIN: Icon = Icon {
    name: "mitsuro-brain",
    view: 16.0,
    body: r#"<path d="M8 3.2c-2.6 0-4.5 1.8-4.5 4.2 0 1.4.6 2.5 1.6 3.3.3.25.5.6.5 1v.8h4.8v-.8c0-.4.2-.75.5-1 1-.8 1.6-1.9 1.6-3.3 0-2.4-1.9-4.2-4.5-4.2Z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><path d="M6.2 14h3.6" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static ICON_BOLT: Icon = Icon {
    name: "mitsuro-bolt",
    view: 16.0,
    body: r#"<path d="M9 2.2 4.3 8.5h3.5L7 13.8l4.7-6.3H8.2L9 2.2Z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/>"#,
};

pub static ICON_CODE: Icon = Icon {
    name: "mitsuro-code",
    view: 16.0,
    body: r#"<path d="M5.5 5 2.5 8l3 3M10.5 5l3 3-3 3M8.8 3.8l-1.6 8.4" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_CHAT: Icon = Icon {
    name: "mitsuro-chat",
    view: 16.0,
    body: r#"<path d="M3 4.5C3 3.67 3.67 3 4.5 3h7c.83 0 1.5.67 1.5 1.5v5c0 .83-.67 1.5-1.5 1.5H6.5L3.5 13.2V11H4.5C3.67 11 3 10.33 3 9.5v-5Z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/>"#,
};

pub static ICON_GIT: Icon = Icon {
    name: "mitsuro-git",
    view: 16.0,
    body: r#"<circle cx="5" cy="4" r="1.6" fill="none" stroke="currentColor" stroke-width="1.35"/><circle cx="5" cy="12" r="1.6" fill="none" stroke="currentColor" stroke-width="1.35"/><circle cx="11.2" cy="6.2" r="1.6" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M5 5.6v4.8M11.2 7.8c0 2-1.8 2.6-6.2 2.6" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static ICON_PLAN: Icon = Icon {
    name: "mitsuro-plan",
    view: 16.0,
    body: r#"<rect x="3" y="2.6" width="10" height="10.8" rx="1.8" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M5.5 6h5M5.5 8.5h5M5.5 11h3" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static ICON_SKILLS: Icon = Icon {
    name: "mitsuro-skills",
    view: 16.0,
    body: r#"<path d="M8 2.4 9.5 6l3.9.4-3 2.5.9 3.8L8 10.7l-3.3 2 .9-3.8-3-2.5L6.5 6 8 2.4Z" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/>"#,
};

pub static ICON_MEMORY: Icon = Icon {
    name: "mitsuro-memory",
    view: 16.0,
    body: r#"<rect x="2.8" y="3.2" width="10.4" height="9.6" rx="2" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M5.6 6.5h4.8M5.6 9.5h3.2" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static ICON_PLUG: Icon = Icon {
    name: "mitsuro-plug",
    view: 16.0,
    body: r#"<path d="M6 2.8v2.6M10 2.8v2.6M4.2 5.4h7.6v2.3c0 2.1-1.7 3.8-3.8 3.8s-3.8-1.7-3.8-3.8V5.4ZM8 11.5v2" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_BACK: Icon = Icon {
    name: "mitsuro-back",
    view: 16.0,
    body: r#"<path d="M10 3.5 5.5 8l4.5 4.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_REFRESH: Icon = Icon {
    name: "mitsuro-refresh",
    view: 16.0,
    body: r#"<path d="M12.5 8a4.5 4.5 0 1 1-1.2-3.05M12.5 3.2v2.4h-2.4" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_TRASH: Icon = Icon {
    name: "mitsuro-trash",
    view: 16.0,
    body: r#"<path d="M3.2 4.6h9.6M6 4.6V3.4c0-.44.36-.8.8-.8h2.4c.44 0 .8.36.8.8v1.2M4.8 4.6l.6 8.2c.04.45.42.8.88.8h3.44c.46 0 .84-.35.88-.8l.6-8.2" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_CHECK: Icon = Icon {
    name: "mitsuro-check",
    view: 16.0,
    body: r#"<path d="M3.5 8.2 6.5 11.2 12.5 4.8" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_CHEVRON_DOWN: Icon = Icon {
    name: "mitsuro-chevron-down",
    view: 16.0,
    body: r#"<path d="M4.2 6.2 8 10l3.8-3.8" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_COMPOSE: Icon = Icon {
    name: "mitsuro-compose",
    view: 16.0,
    body: r#"<path d="M9.5 3H4.2C3.54 3 3 3.54 3 4.2v7.6c0 .66.54 1.2 1.2 1.2h7.6c.66 0 1.2-.54 1.2-1.2V6.5" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><path d="M7.5 8.5 13 3M10.5 3H13v2.5" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_FOLDER_PLUS: Icon = Icon {
    name: "mitsuro-folder-plus",
    view: 16.0,
    body: r#"<path d="M2 4.5C2 3.67 2.67 3 3.5 3h3.09c.4 0 .78.16 1.06.44l.91.91c.28.28.66.44 1.06.44H12.5c.83 0 1.5.67 1.5 1.5v5.21c0 .83-.67 1.5-1.5 1.5h-9C2.67 13 2 12.33 2 11.5v-7Z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><path d="M8 7v3.6M6.2 8.8h3.6" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

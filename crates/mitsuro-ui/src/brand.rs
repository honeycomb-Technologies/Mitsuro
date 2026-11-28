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

pub static ICON_TERMINAL: Icon = Icon {
    name: "mitsuro-terminal",
    view: 16.0,
    body: r#"<rect x="2.2" y="3" width="11.6" height="10" rx="2" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M5 6.4 7.2 8.2 5 10M8.4 10h2.6" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_FILE: Icon = Icon {
    name: "mitsuro-file",
    view: 16.0,
    body: r#"<path d="M4.2 2.4h4.8l3 3v8.2c0 .66-.54 1.2-1.2 1.2H4.2c-.66 0-1.2-.54-1.2-1.2V3.6c0-.66.54-1.2 1.2-1.2Z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><path d="M8.8 2.4v3.2H12" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/>"#,
};

pub static ICON_EDIT: Icon = Icon {
    name: "mitsuro-edit",
    view: 16.0,
    body: r#"<path d="M10.9 2.7 13.3 5.1 6.1 12.3 3 13l.7-3.1 7.2-7.2Z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/>"#,
};

pub static ICON_SEARCH: Icon = Icon {
    name: "mitsuro-search",
    view: 16.0,
    body: r#"<circle cx="7.2" cy="7.2" r="4.2" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M10.5 10.5 13.4 13.4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};

pub static ICON_AGENT: Icon = Icon {
    name: "mitsuro-agent",
    view: 16.0,
    body: r#"<circle cx="8" cy="4.2" r="1.8" fill="none" stroke="currentColor" stroke-width="1.35"/><circle cx="4" cy="11.6" r="1.6" fill="none" stroke="currentColor" stroke-width="1.35"/><circle cx="12" cy="11.6" r="1.6" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M7.1 5.8 4.8 10.1M8.9 5.8l2.3 4.3" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

pub static ICON_TOOL: Icon = Icon {
    name: "mitsuro-tool",
    view: 16.0,
    body: r#"<path d="M10.8 2.8a3.2 3.2 0 0 0-3.9 4.2l-3.7 3.7a1.3 1.3 0 1 0 1.8 1.8l3.7-3.7a3.2 3.2 0 0 0 4.2-3.9l-1.8 1.8-1.9-1.9 1.6-2Z" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/>"#,
};

pub static ICON_CLOSE: Icon = Icon {
    name: "mitsuro-close",
    view: 16.0,
    body: r#"<path d="M4.5 4.5 11.5 11.5M11.5 4.5l-7 7" fill="none" stroke="currentColor" stroke-width="1.55" stroke-linecap="round"/>"#,
};

pub static ICON_QUESTION: Icon = Icon {
    name: "mitsuro-question",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.6" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M6.4 6.2a1.7 1.7 0 1 1 2.4 1.5c-.5.25-.8.65-.8 1.2v.4" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/><circle cx="8" cy="11.5" r=".75" fill="currentColor"/>"#,
};

pub static ICON_LINK: Icon = Icon {
    name: "mitsuro-link",
    view: 16.0,
    body: r#"<path d="M6.8 9.2 9.2 6.8M5.8 6.4 4.2 8a2.3 2.3 0 1 0 3.2 3.2l1.6-1.6M10.2 9.6l1.6-1.6a2.3 2.3 0 0 0-3.2-3.2L7 6.4" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_COMPRESS: Icon = Icon {
    name: "mitsuro-compress",
    view: 16.0,
    body: r#"<path d="M3 8h10M8 2.6v3.2M6.2 4.1 8 5.9l1.8-1.8M8 13.4v-3.2M6.2 11.9 8 10.1l1.8 1.8" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_PLAY: Icon = Icon {
    name: "mitsuro-play",
    view: 16.0,
    body: r#"<path d="M5 3.6 12.2 8 5 12.4V3.6Z" fill="currentColor"/>"#,
};

pub static ICON_ARROW_DOWN: Icon = Icon {
    name: "mitsuro-arrow-down",
    view: 16.0,
    body: r#"<path d="M8 3.5v9M4.25 8.75 8 12.5l3.75-3.75" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_COPY: Icon = Icon {
    name: "mitsuro-copy",
    view: 16.0,
    body: r#"<rect x="5.4" y="5.4" width="7.6" height="7.6" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M3.6 10.6H3a1 1 0 0 1-1-1V3a1 1 0 0 1 1-1h6.6a1 1 0 0 1 1 1v.6" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static ICON_GLOBE: Icon = Icon {
    name: "mitsuro-globe",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.5" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M2.7 8h10.6M8 2.5c1.6 1.5 2.4 3.4 2.4 5.5S9.6 12 8 13.5C6.4 12 5.6 10.1 5.6 8S6.4 4 8 2.5Z" fill="none" stroke="currentColor" stroke-width="1.25"/>"#,
};

pub static ICON_DIFF: Icon = Icon {
    name: "mitsuro-diff",
    view: 16.0,
    body: r#"<rect x="2.6" y="2.6" width="10.8" height="10.8" rx="2" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M8 4.8v3.2M6.4 6.4h3.2M6.4 10.4h3.2" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static ICON_ARTIFACT: Icon = Icon {
    name: "mitsuro-artifact",
    view: 16.0,
    body: r#"<path d="M4 2.4h5.2l2.8 2.8v8.4c0 .55-.45 1-1 1H4c-.55 0-1-.45-1-1V3.4c0-.55.45-1 1-1Z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><path d="M5.4 8h5.2M5.4 10.5h3.6" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

pub static ICON_PANEL_RIGHT: Icon = Icon {
    name: "mitsuro-panel-right",
    view: 16.0,
    body: r#"<rect x="2.2" y="2.8" width="11.6" height="10.4" rx="2" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M10.2 3v10" fill="none" stroke="currentColor" stroke-width="1.35"/>"#,
};

pub static ICON_EXTERNAL: Icon = Icon {
    name: "mitsuro-external",
    view: 16.0,
    body: r#"<path d="M9.5 2.8h3.7v3.7M13.2 2.8 7.5 8.5M12 9.2v2.6c0 .66-.54 1.2-1.2 1.2H4.2c-.66 0-1.2-.54-1.2-1.2V5.2C3 4.54 3.54 4 4.2 4h2.6" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_FORWARD: Icon = Icon {
    name: "mitsuro-forward",
    view: 16.0,
    body: r#"<path d="M6 3.5 10.5 8 6 12.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_EYE: Icon = Icon {
    name: "mitsuro-eye",
    view: 16.0,
    body: r#"<path d="M2.2 8s2.2-3.8 5.8-3.8S13.8 8 13.8 8s-2.2 3.8-5.8 3.8S2.2 8 2.2 8Z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><circle cx="8" cy="8" r="1.7" fill="none" stroke="currentColor" stroke-width="1.35"/>"#,
};

pub static ICON_EXPAND: Icon = Icon {
    name: "mitsuro-expand",
    view: 16.0,
    body: r#"<path d="M6 3H3v3M10 3h3v3M6 13H3v-3M10 13h3v-3" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_MONITOR: Icon = Icon {
    name: "mitsuro-monitor",
    view: 16.0,
    body: r#"<rect x="2.2" y="3" width="11.6" height="7.6" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M5.8 13h4.4M8 10.6V13" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static ICON_SMARTPHONE: Icon = Icon {
    name: "mitsuro-smartphone",
    view: 16.0,
    body: r#"<rect x="4.6" y="2.2" width="6.8" height="11.6" rx="1.4" fill="none" stroke="currentColor" stroke-width="1.35"/><circle cx="8" cy="11.4" r=".6" fill="currentColor"/>"#,
};

// ---------------------------------------------------------------------------
// Canonical Provider Brand Marks (`assets/provider-logos/*.svg`)
// ---------------------------------------------------------------------------

/// Official OpenCode Console mark (`assets/provider-logos/opencode.svg`, 24x30 centered in 32x32).
pub static ICON_PROVIDER_OPENCODE: Icon = Icon {
    name: "mitsuro-provider-opencode",
    view: 32.0,
    body: r#"<path fill="currentColor" fill-opacity="0.4" transform="translate(4 1)" d="M18 24H6V12H18V24Z"/><path fill="currentColor" fill-rule="evenodd" transform="translate(4 1)" d="M18 6H6V24H18V6ZM24 30H0V0H24V30Z"/>"#,
};

/// OpenCode Go mark (`assets/provider-logos/opencode-go.svg`, 38x30 centered in 40x40).
pub static ICON_PROVIDER_OPENCODE_GO: Icon = Icon {
    name: "mitsuro-provider-opencode-go",
    view: 40.0,
    body: r#"<path fill="currentColor" fill-opacity="0.4" transform="translate(1 5)" d="M18 24H6V12H18V24Z"/><path fill="currentColor" fill-rule="evenodd" transform="translate(1 5)" d="M18 6H6V24H18V6ZM24 30H0V0H24V30Z"/><path fill="currentColor" transform="translate(1 5)" d="M28 9H33L38 15L33 21H28L33 15L28 9Z"/>"#,
};

/// Official OpenAI blossom mark (`assets/provider-logos/openai.svg`).
pub static ICON_PROVIDER_OPENAI: Icon = Icon {
    name: "mitsuro-provider-openai",
    view: 20.0,
    body: r#"<path fill="currentColor" d="M11.248 18.25q-.825 0-1.568-.314a4.3 4.3 0 0 1-1.32-.874 4 4 0 0 1-1.304.214 4 4 0 0 1-2.046-.544 4.27 4.27 0 0 1-1.518-1.485 4 4 0 0 1-.56-2.095q0-.48.131-1.04A4.4 4.4 0 0 1 2.04 10.71a4.07 4.07 0 0 1 .017-3.4 4.2 4.2 0 0 1 1.056-1.418 3.8 3.8 0 0 1 1.6-.842 3.9 3.9 0 0 1 .76-1.683q.593-.759 1.451-1.188a4.04 4.04 0 0 1 1.832-.429q.825 0 1.567.313.742.314 1.32.875a4 4 0 0 1 1.304-.215q1.106 0 2.046.545a4.14 4.14 0 0 1 1.501 1.485q.578.941.578 2.095 0 .48-.132 1.04.66.61 1.023 1.419.363.792.363 1.666 0 .892-.38 1.717a4.3 4.3 0 0 1-1.072 1.435 3.8 3.8 0 0 1-1.584.825 3.8 3.8 0 0 1-.775 1.683 4.06 4.06 0 0 1-1.436 1.188 4.04 4.04 0 0 1-1.832.429m-4.076-2.062q.825 0 1.435-.347l3.103-1.782a.36.36 0 0 0 .164-.313v-1.42L7.881 14.62a.67.67 0 0 1-.726 0l-3.118-1.798a.5.5 0 0 1-.017.115v.198q0 .841.396 1.551.413.693 1.139 1.089a3.2 3.2 0 0 0 1.617.412m.165-2.69a.4.4 0 0 0 .181.05q.083 0 .165-.05l1.238-.71-3.977-2.31a.7.7 0 0 1-.363-.643v-3.58q-.825.362-1.32 1.122a2.9 2.9 0 0 0-.495 1.65q0 .809.413 1.55.412.743 1.072 1.123zm3.91 3.663q.875 0 1.585-.396a2.96 2.96 0 0 0 1.534-2.64v-3.564a.32.32 0 0 0-.165-.297l-1.254-.726v4.604a.7.7 0 0 1-.363.643l-3.119 1.799a3 3 0 0 0 1.783.577m.627-6.039V8.878L10.01 7.822 8.129 8.878v2.244l1.881 1.056zM7.057 5.859a.7.7 0 0 1 .363-.644l3.119-1.798a3 3 0 0 0-1.782-.578q-.874 0-1.584.396A2.96 2.96 0 0 0 6.05 4.324a3.07 3.07 0 0 0-.396 1.551v3.547q0 .199.165.314l1.237.726zm8.383 7.887q.825-.364 1.303-1.123.495-.758.495-1.65a3.15 3.15 0 0 0-.412-1.55q-.413-.743-1.073-1.123l-3.086-1.782q-.099-.065-.181-.049a.3.3 0 0 0-.165.05l-1.238.692 3.993 2.327a.6.6 0 0 1 .264.264.64.64 0 0 1 .1.363zm-3.317-8.382a.63.63 0 0 1 .726 0l3.135 1.831v-.297q0-.792-.396-1.501a2.86 2.86 0 0 0-1.105-1.155q-.71-.43-1.65-.43-.825 0-1.436.347L8.294 5.941a.36.36 0 0 0-.165.314v1.418z"/>"#,
};

/// Official Anthropic mark (`assets/provider-logos/anthropic.svg`).
pub static ICON_PROVIDER_ANTHROPIC: Icon = Icon {
    name: "mitsuro-provider-anthropic",
    view: 24.0,
    body: r#"<path fill="currentColor" d="M17.3041 3.541h-3.6718l6.696 16.918H24Zm-10.6082 0L0 20.459h3.7442l1.3693-3.5527h7.0052l1.3693 3.5528h3.7442L10.5363 3.5409Zm-.3712 10.2232 2.2914-5.9456 2.2914 5.9456Z"/>"#,
};

/// Official xAI / Grok mark (`assets/provider-logos/xai.svg`, centered in 520x520).
pub static ICON_PROVIDER_XAI: Icon = Icon {
    name: "mitsuro-provider-xai",
    view: 520.0,
    body: r#"<path fill="currentColor" transform="translate(27 1.5)" d="M0.12 182.71 L234.14 516.92 L338.15 516.92 L104.13 182.71 Z"/><path fill="currentColor" transform="translate(27 1.5)" d="M0 516.92 L104.08 516.92 L156.08 442.67 L104.04 368.34 Z"/><path fill="currentColor" transform="translate(27 1.5)" d="M466.04 0 L361.96 0 L182.1 256.86 L234.15 331.18 Z"/><path fill="currentColor" transform="translate(27 1.5)" d="M380.78 516.92 L466.04 516.92 L466.04 37.16 L380.78 158.92 Z"/>"#,
};

/// Official MiniMax wave mark (`assets/provider-logos/minimax.svg`).
pub static ICON_PROVIDER_MINIMAX: Icon = Icon {
    name: "mitsuro-provider-minimax",
    view: 24.0,
    body: r#"<path fill="currentColor" d="M11.43 3.92a.86.86 0 1 0-1.718 0v14.236a1.999 1.999 0 0 1-3.997 0V9.022a.86.86 0 1 0-1.718 0v3.87a1.999 1.999 0 0 1-3.997 0V11.49a.57.57 0 0 1 1.139 0v1.404a.86.86 0 0 0 1.719 0V9.022a1.999 1.999 0 0 1 3.997 0v9.134a.86.86 0 0 0 1.719 0V3.92a1.998 1.998 0 1 1 3.996 0v11.788a.57.57 0 1 1-1.139 0zm10.572 3.105a2 2 0 0 0-1.999 1.997v7.63a.86.86 0 0 1-1.718 0V3.923a1.999 1.999 0 0 0-3.997 0v16.16a.86.86 0 0 1-1.719 0V18.08a.57.57 0 1 0-1.138 0v2a1.998 1.998 0 0 0 3.996 0V3.92a.86.86 0 0 1 1.719 0v12.73a1.999 1.999 0 0 0 3.996 0V9.023a.86.86 0 1 1 1.72 0v6.686a.57.57 0 0 0 1.138 0V9.022a2 2 0 0 0-1.998-1.997"/>"#,
};

/// Official OpenRouter mark (`assets/provider-logos/openrouter.svg`, centered in 1024x1024).
pub static ICON_PROVIDER_OPENROUTER: Icon = Icon {
    name: "mitsuro-provider-openrouter",
    view: 1024.0,
    body: r#"<path fill="currentColor" fill-rule="evenodd" transform="translate(0 147)" d="M795.893 0C915.776 0 1012.95 97.9963 1012.95 218.88C1012.95 339.764 915.776 437.76 795.893 437.76L1011.2 654.869C1038.55 682.447 1019.18 729.6 980.504 729.6H361.77C161.97 729.6 0 566.273 0 364.8C0 163.327 161.97 0 361.77 0L795.893 0ZM361.77 145.92C241.89 145.92 144.708 243.916 144.708 364.8C144.708 485.684 241.89 583.68 361.77 583.68C481.649 583.68 578.831 485.684 578.831 364.8C578.831 243.916 481.649 145.92 361.77 145.92Z"/>"#,
};

/// Official Z.ai mark (`assets/provider-logos/zai.svg`, centered in 56x56).
pub static ICON_PROVIDER_ZAI: Icon = Icon {
    name: "mitsuro-provider-zai",
    view: 56.0,
    body: r#"<path fill="currentColor" transform="translate(0 5)" d="M29.4256 0.436371L24.2163 7.04244H3.52728L8.73286 0.436371H29.4256Z"/><path fill="currentColor" transform="translate(0 5)" d="M52.2648 38.5712L47.0592 45.1739H26.4422L31.644 38.5712H52.2648Z"/><path fill="currentColor" transform="translate(0 5)" d="M55.9614 0.436371L20.7049 45.1742H0.0390625L5.24089 38.5715L16.7845 24.1041L30.0903 7.04244L35.2955 0.436371H55.9614Z"/>"#,
};

/// Exo wordmark icon (20x5 centered in 20x20).
pub static ICON_PROVIDER_EXO: Icon = Icon {
    name: "mitsuro-provider-exo",
    view: 20.0,
    body: r#"<path fill="currentColor" fill-rule="evenodd" transform="translate(0 7.5)" d="M1 0H5V1H6V3H2V4H6V5H1V4H0V1H1ZM2 1V2H4V1Z"/><path fill="currentColor" transform="translate(0 7.5)" d="M7 0H9V1H11V0H13V1H12V2H11V3H12V4H13V5H11V4H9V5H7V4H8V3H9V2H8V1H7Z"/><path fill="currentColor" fill-rule="evenodd" transform="translate(0 7.5)" d="M15 0H19V1H20V4H19V5H15V4H14V1H15ZM16 1V4H18V1Z"/>"#,
};

/// Resolve the canonical brand SVG icon for a provider ID or display name.
pub fn provider_icon(provider_id_or_name: &str) -> Option<&'static Icon> {
    let compact: String = provider_id_or_name
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    if compact.is_empty() || compact.contains("openaicompatible") || compact == "local" {
        return None;
    }
    if compact.contains("opencodego") {
        return Some(&ICON_PROVIDER_OPENCODE_GO);
    }
    if compact.contains("opencode") {
        return Some(&ICON_PROVIDER_OPENCODE);
    }
    if compact.contains("openai") {
        return Some(&ICON_PROVIDER_OPENAI);
    }
    if compact.contains("anthropic") || compact.contains("claude") {
        return Some(&ICON_PROVIDER_ANTHROPIC);
    }
    if compact.contains("openrouter") {
        return Some(&ICON_PROVIDER_OPENROUTER);
    }
    if compact.contains("minimax") {
        return Some(&ICON_PROVIDER_MINIMAX);
    }
    if compact == "xai" || compact.contains("grok") {
        return Some(&ICON_PROVIDER_XAI);
    }
    if compact == "zai" || compact.contains("zai") || compact.contains("zhipu") {
        return Some(&ICON_PROVIDER_ZAI);
    }
    if compact == "exo" || compact.starts_with("exo") {
        return Some(&ICON_PROVIDER_EXO);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_icon_resolves_opencode_and_known_providers() {
        assert_eq!(
            provider_icon("opencode_go").map(|icon| icon.name),
            Some(ICON_PROVIDER_OPENCODE_GO.name)
        );
        assert_eq!(
            provider_icon("OpenCode Go").map(|icon| icon.name),
            Some(ICON_PROVIDER_OPENCODE_GO.name)
        );
        assert_eq!(
            provider_icon("opencode").map(|icon| icon.name),
            Some(ICON_PROVIDER_OPENCODE.name)
        );
        assert_eq!(
            provider_icon("OpenCode Console").map(|icon| icon.name),
            Some(ICON_PROVIDER_OPENCODE.name)
        );
        assert_eq!(
            provider_icon("anthropic").map(|icon| icon.name),
            Some(ICON_PROVIDER_ANTHROPIC.name)
        );
        assert_eq!(
            provider_icon("openai").map(|icon| icon.name),
            Some(ICON_PROVIDER_OPENAI.name)
        );
        assert_eq!(
            provider_icon("grok").map(|icon| icon.name),
            Some(ICON_PROVIDER_XAI.name)
        );
        assert_eq!(
            provider_icon("z_ai").map(|icon| icon.name),
            Some(ICON_PROVIDER_ZAI.name)
        );
        assert_eq!(
            provider_icon("openrouter").map(|icon| icon.name),
            Some(ICON_PROVIDER_OPENROUTER.name)
        );
        assert!(provider_icon("openai_compatible").is_none());
        assert!(provider_icon("ollama").is_none());
    }
}

//! Claude-Code-style loadable interactive Artifacts model & conversation extractor.
//!
//! Unifies three artifact sources into one clickable, inspectable substrate:
//! 1. **Conversation Artifacts** — fenced `html`, `svg`, `mermaid`, `jsx`/`tsx`, or explicit
//!    `<artifact title="..." type="...">` blocks generated in assistant turns.
//! 2. **Agent-Written Files** — workspace files created by `Write` tool calls (`.html`, `.svg`,
//!    `.md`, `.tsx`, `.jsx`, `.mmd`, code files), hydrated on demand via `GET /api/files`.
//! 3. **Server Reports / Papers** — durable project reports from `GET /api/reports` &
//!    `GET /api/reports/:id`, with Markdown rendering and `Promote to Memory`.

use crate::state::{ChatTurn, TurnRole};

/// Semantic artifact presentation kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArtifactKind {
    Html,
    Pdf,
    Video,
    Image,
    Binary,
    Svg,
    React,
    Mermaid,
    Markdown,
    Code,
}

impl ArtifactKind {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Html => "HTML App",
            Self::Pdf => "PDF",
            Self::Video => "Video",
            Self::Image => "Image",
            Self::Binary => "File",
            Self::Svg => "SVG",
            Self::React => "React",
            Self::Mermaid => "Diagram",
            Self::Markdown => "Document",
            Self::Code => "Code",
        }
    }

    pub fn supports_webview(self) -> bool {
        matches!(
            self,
            Self::Html
                | Self::Pdf
                | Self::Video
                | Self::Svg
                | Self::React
                | Self::Mermaid
                | Self::Markdown
        )
    }

    pub fn supports_inline_preview(self) -> bool {
        matches!(
            self,
            Self::Html
                | Self::Pdf
                | Self::Video
                | Self::Svg
                | Self::React
                | Self::Mermaid
                | Self::Markdown
        )
    }

    pub fn from_extension(path: &str) -> Option<Self> {
        let clean = path.split(['?', '#']).next().unwrap_or(path);
        let ext = clean.rsplit('.').next()?.to_ascii_lowercase();
        match ext.as_str() {
            "html" | "htm" => Some(Self::Html),
            "pdf" => Some(Self::Pdf),
            "mp4" | "webm" | "mov" | "m4v" | "mkv" => Some(Self::Video),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "bmp" | "ico" => Some(Self::Image),
            "zip" | "tar" | "gz" | "gzip" | "tgz" | "7z" | "apk" | "aab" | "ipa" | "dmg"
            | "appimage" | "deb" | "exe" | "pck" | "iso" => Some(Self::Binary),
            "svg" => Some(Self::Svg),
            "jsx" | "tsx" => Some(Self::React),
            "mmd" | "mermaid" => Some(Self::Mermaid),
            "md" | "markdown" | "csv" => Some(Self::Markdown),
            "rs" | "ts" | "js" | "py" | "go" | "css" | "json" | "toml" | "yaml" | "yml" | "sql"
            | "sh" | "gd" | "gdshader" | "tscn" | "tres" | "cfg" | "ini" => Some(Self::Code),
            _ => None,
        }
    }

    pub fn from_fence_lang(lang: &str) -> Option<Self> {
        match lang.trim().to_ascii_lowercase().as_str() {
            "html" | "htm" => Some(Self::Html),
            "svg" => Some(Self::Svg),
            "jsx" | "tsx" | "react" => Some(Self::React),
            "mermaid" => Some(Self::Mermaid),
            "md" | "markdown" => Some(Self::Markdown),
            _ => None,
        }
    }
}

/// Active viewer tab for an opened artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ArtifactViewMode {
    #[default]
    Preview,
    Code,
}

/// Provenance of an artifact so clicking can hydrate from server when needed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactOrigin {
    ServerReport { report_id: String },
    ConversationTurn { turn_id: String, index: usize },
    WorkspaceFile { path: String },
}

/// A full loadable artifact card + content payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactRecord {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub kind: ArtifactKind,
    pub language: String,
    pub content: Option<String>,
    pub tags: Vec<String>,
    pub sources: Vec<String>,
    pub created_at: String,
    pub file_path: Option<String>,
    pub origin: ArtifactOrigin,
    pub loading: bool,
}

impl ArtifactRecord {
    pub fn is_server_report(&self) -> bool {
        matches!(self.origin, ArtifactOrigin::ServerReport { .. })
    }
}

/// Strip explicit `<artifact ...>...</artifact>` blocks from assistant Markdown prose so the
/// chat displays clean prose paired with clickable inline Artifact Cards (Claude-style).
pub fn strip_xml_artifact_blocks(markdown: &str) -> String {
    if !markdown.contains("<artifact") {
        return markdown.to_string();
    }
    let mut out = String::with_capacity(markdown.len());
    let mut cursor = 0usize;
    while let Some(open_rel) = markdown[cursor..].find("<artifact") {
        let open_start = cursor + open_rel;
        out.push_str(&markdown[cursor..open_start]);
        let Some(open_end_rel) = markdown[open_start..].find('>') else {
            out.push_str(&markdown[open_start..]);
            return out;
        };
        let body_start = open_start + open_end_rel + 1;
        let Some(close_rel) = markdown[body_start..].find("</artifact>") else {
            out.push_str(&markdown[open_start..]);
            return out;
        };
        cursor = body_start + close_rel + "</artifact>".len();
    }
    out.push_str(&markdown[cursor..]);
    out.trim().to_string()
}

/// Extract interactive / loadable artifacts produced within a single assistant chat turn.
pub fn extract_turn_artifacts(turn: &ChatTurn) -> Vec<ArtifactRecord> {
    if turn.role != TurnRole::Assistant {
        return Vec::new();
    }
    let mut artifacts = Vec::new();

    // 1. Explicit `<artifact title="..." type="...">...</artifact>` tags.
    extract_xml_artifacts(&turn.id, &turn.markdown, &mut artifacts);

    // 2. Fenced interactive blocks (`html`, `svg`, `mermaid`, `jsx`/`tsx`, or titled code blocks).
    extract_fenced_artifacts(&turn.id, &turn.markdown, &mut artifacts);

    // 2b. Markdown-linked workspace deliverables (`.pdf`, `.html`, images, `.svg`, `.zip`).
    extract_linked_workspace_artifacts(&turn.id, &turn.markdown, &mut artifacts);

    // 3. Files created/written by `Write` tool calls in this turn.
    for (ti, tool) in turn.tools.iter().enumerate() {
        let lower = tool.name.to_ascii_lowercase();
        if !matches!(lower.as_str(), "write" | "write_file" | "create_file") {
            continue;
        }
        let Some(ref path) = tool.file_path else {
            continue;
        };
        let Some(kind) = ArtifactKind::from_extension(path) else {
            continue;
        };
        if artifacts
            .iter()
            .any(|a| a.file_path.as_deref() == Some(path.as_str()))
        {
            continue;
        }
        let file_name = path.rsplit('/').next().unwrap_or(path).to_string();
        let ext = path
            .rsplit('.')
            .next()
            .unwrap_or("txt")
            .to_ascii_lowercase();
        artifacts.push(ArtifactRecord {
            id: format!("file-{}-{ti}", turn.id),
            title: file_name,
            summary: path.clone(),
            kind,
            language: ext,
            content: None,
            tags: vec!["file".to_string(), kind.badge().to_lowercase()],
            sources: vec![path.clone()],
            created_at: "Turn file".to_string(),
            file_path: Some(path.clone()),
            origin: ArtifactOrigin::WorkspaceFile { path: path.clone() },
            loading: false,
        });
    }

    artifacts
}

/// Extract all unique conversation/file artifacts across a full transcript (newest first).
pub fn collect_transcript_artifacts(turns: &[ChatTurn]) -> Vec<ArtifactRecord> {
    let mut all = Vec::new();
    for turn in turns.iter().rev() {
        let mut found = extract_turn_artifacts(turn);
        found.reverse();
        for item in found {
            if !all
                .iter()
                .any(|existing: &ArtifactRecord| existing.id == item.id)
            {
                all.push(item);
            }
        }
    }
    all
}

fn extract_linked_workspace_artifacts(
    turn_id: &str,
    markdown: &str,
    out: &mut Vec<ArtifactRecord>,
) {
    if !markdown.contains("](") {
        return;
    }
    let bytes = markdown.as_bytes();
    let mut i = 0usize;
    let mut idx = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'[' {
            let Some(close_bracket) = markdown[i + 1..].find(']') else {
                break;
            };
            let label_start = i + 1;
            let label_end = label_start + close_bracket;
            if label_end + 1 < bytes.len() && bytes[label_end + 1] == b'(' {
                if let Some(close_paren) = markdown[label_end + 2..].find(')') {
                    let href_start = label_end + 2;
                    let href_end = href_start + close_paren;
                    let raw_label = markdown[label_start..label_end]
                        .replace(['*', '`', '_'], "")
                        .trim()
                        .to_string();
                    let raw_href = markdown[href_start..href_end]
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .trim();
                    let is_external = raw_href.starts_with("http://")
                        || raw_href.starts_with("https://")
                        || raw_href.starts_with("mailto:")
                        || raw_href.starts_with('#')
                        || raw_href.starts_with("//");
                    if !raw_href.is_empty() && !is_external && !raw_href.contains("..") {
                        let clean_path = raw_href
                            .strip_prefix("file://")
                            .or_else(|| raw_href.strip_prefix("sandbox://"))
                            .unwrap_or(raw_href)
                            .split(['?', '#'])
                            .next()
                            .unwrap_or("")
                            .trim();
                        if let Some(kind) = ArtifactKind::from_extension(clean_path) {
                            let is_deliverable = matches!(
                                kind,
                                ArtifactKind::Html
                                    | ArtifactKind::Pdf
                                    | ArtifactKind::Video
                                    | ArtifactKind::Image
                                    | ArtifactKind::Binary
                                    | ArtifactKind::Svg
                            ) || clean_path.to_ascii_lowercase().ends_with(".csv");
                            if is_deliverable
                                && !out
                                    .iter()
                                    .any(|a| a.file_path.as_deref() == Some(clean_path))
                            {
                                let file_name = clean_path
                                    .rsplit('/')
                                    .next()
                                    .unwrap_or(clean_path)
                                    .to_string();
                                let ext = clean_path
                                    .rsplit('.')
                                    .next()
                                    .unwrap_or("file")
                                    .to_ascii_lowercase();
                                let title = if raw_label.chars().count() >= 3 {
                                    raw_label
                                } else {
                                    file_name.clone()
                                };
                                out.push(ArtifactRecord {
                                    id: format!("link-{turn_id}-{idx}"),
                                    title,
                                    summary: clean_path.to_string(),
                                    kind,
                                    language: ext,
                                    content: None,
                                    tags: vec![
                                        "deliverable".to_string(),
                                        kind.badge().to_lowercase(),
                                    ],
                                    sources: vec![clean_path.to_string()],
                                    created_at: "Turn deliverable".to_string(),
                                    file_path: Some(clean_path.to_string()),
                                    origin: ArtifactOrigin::WorkspaceFile {
                                        path: clean_path.to_string(),
                                    },
                                    loading: false,
                                });
                                idx += 1;
                            }
                        }
                    }
                    i = href_end + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
}

fn extract_xml_artifacts(turn_id: &str, markdown: &str, out: &mut Vec<ArtifactRecord>) {
    let mut cursor = 0usize;
    let mut idx = 0usize;
    while let Some(open_rel) = markdown[cursor..].find("<artifact") {
        let open_start = cursor + open_rel;
        let Some(open_end_rel) = markdown[open_start..].find('>') else {
            break;
        };
        let header = &markdown[open_start..open_start + open_end_rel];
        let body_start = open_start + open_end_rel + 1;
        let Some(close_rel) = markdown[body_start..].find("</artifact>") else {
            break;
        };
        let body = markdown[body_start..body_start + close_rel]
            .trim()
            .to_string();
        cursor = body_start + close_rel + "</artifact>".len();
        if body.is_empty() {
            continue;
        }
        let title = parse_attr(header, "title").unwrap_or_else(|| format!("Artifact {}", idx + 1));
        let raw_type = parse_attr(header, "type")
            .or_else(|| parse_attr(header, "language"))
            .unwrap_or_else(|| "html".to_string());
        let kind = ArtifactKind::from_fence_lang(&raw_type).unwrap_or(ArtifactKind::Code);
        out.push(ArtifactRecord {
            id: format!("xml-{turn_id}-{idx}"),
            title,
            summary: summarize_artifact(&body, kind),
            kind,
            language: raw_type,
            content: Some(body),
            tags: vec![kind.badge().to_lowercase()],
            sources: Vec::new(),
            created_at: "In thread".to_string(),
            file_path: None,
            origin: ArtifactOrigin::ConversationTurn {
                turn_id: turn_id.to_string(),
                index: idx,
            },
            loading: false,
        });
        idx += 1;
    }
}

fn extract_fenced_artifacts(turn_id: &str, markdown: &str, out: &mut Vec<ArtifactRecord>) {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut i = 0usize;
    let mut block_idx = 0usize;

    while i < lines.len() {
        let trimmed = lines[i].trim_start();
        if !trimmed.starts_with("```") {
            i += 1;
            continue;
        }
        let fence_len = trimmed.bytes().take_while(|&b| b == b'`').count();
        let info = trimmed[fence_len..].trim();
        let lang = info
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let explicit_title = parse_attr(info, "title").or_else(|| parse_attr(info, "file"));

        let mut body_lines = Vec::new();
        i += 1;
        let mut closed = false;
        while i < lines.len() {
            let candidate = lines[i].trim();
            if candidate.starts_with(&"`".repeat(fence_len)) && candidate.bytes().all(|b| b == b'`')
            {
                closed = true;
                i += 1;
                break;
            }
            body_lines.push(lines[i]);
            i += 1;
        }
        if !closed {
            break;
        }

        let body = body_lines.join("\n").trim().to_string();
        if body.is_empty() {
            continue;
        }

        let detected_kind = match ArtifactKind::from_fence_lang(&lang) {
            Some(ArtifactKind::Html) if body.len() >= 24 => Some(ArtifactKind::Html),
            Some(ArtifactKind::Svg) if body.contains("<svg") => Some(ArtifactKind::Svg),
            Some(ArtifactKind::Mermaid) if body.len() >= 12 => Some(ArtifactKind::Mermaid),
            Some(ArtifactKind::React) if body.len() >= 40 => Some(ArtifactKind::React),
            Some(ArtifactKind::Markdown) if explicit_title.is_some() && body.len() >= 80 => {
                Some(ArtifactKind::Markdown)
            }
            None if explicit_title.is_some() && body.len() >= 40 => Some(ArtifactKind::Code),
            _ => None,
        };

        let Some(kind) = detected_kind else {
            continue;
        };

        let title = explicit_title.unwrap_or_else(|| infer_artifact_title(&body, kind, block_idx));
        let lang_label = if lang.is_empty() {
            kind.badge().to_lowercase()
        } else {
            lang
        };

        out.push(ArtifactRecord {
            id: format!("art-{turn_id}-{block_idx}"),
            title,
            summary: summarize_artifact(&body, kind),
            kind,
            language: lang_label,
            content: Some(body),
            tags: vec![kind.badge().to_lowercase()],
            sources: Vec::new(),
            created_at: "In thread".to_string(),
            file_path: None,
            origin: ArtifactOrigin::ConversationTurn {
                turn_id: turn_id.to_string(),
                index: block_idx,
            },
            loading: false,
        });
        block_idx += 1;
    }
}

fn parse_attr(text: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=");
    let pos = text.find(&needle)?;
    let rest = text[pos + needle.len()..].trim_start();
    if let Some(quoted) = rest.strip_prefix('"') {
        let end = quoted.find('"')?;
        Some(quoted[..end].trim().to_string())
    } else if let Some(quoted) = rest.strip_prefix('\'') {
        let end = quoted.find('\'')?;
        Some(quoted[..end].trim().to_string())
    } else {
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '>')
            .unwrap_or(rest.len());
        let val = rest[..end].trim();
        (!val.is_empty()).then(|| val.to_string())
    }
}

fn infer_artifact_title(body: &str, kind: ArtifactKind, idx: usize) -> String {
    match kind {
        ArtifactKind::Html => {
            if let Some(start) = body.find("<title>") {
                let after = &body[start + 7..];
                if let Some(end) = after.find("</title>") {
                    let t = after[..end].trim();
                    if !t.is_empty() {
                        return t.to_string();
                    }
                }
            }
            if let Some(start) = body.find("<h1") {
                if let Some(gt) = body[start..].find('>') {
                    let after = &body[start + gt + 1..];
                    if let Some(end) = after.find("</h1>") {
                        let t = after[..end].trim();
                        if !t.is_empty() && !t.contains('<') {
                            return t.to_string();
                        }
                    }
                }
            }
            format!("Interactive HTML Artifact {}", idx + 1)
        }
        ArtifactKind::Svg => format!("Vector Graphic {}", idx + 1),
        ArtifactKind::Mermaid => {
            let first = body.lines().next().unwrap_or("").trim();
            if first.starts_with("sequenceDiagram") {
                "Sequence Diagram".to_string()
            } else if first.starts_with("flowchart") || first.starts_with("graph") {
                "Architecture Flowchart".to_string()
            } else if first.starts_with("erDiagram") {
                "Entity Diagram".to_string()
            } else {
                format!("Mermaid Diagram {}", idx + 1)
            }
        }
        ArtifactKind::React => {
            for line in body.lines().take(12) {
                let trimmed = line.trim();
                for prefix in [
                    "export default function ",
                    "export function ",
                    "function ",
                    "const ",
                ] {
                    if let Some(rest) = trimmed.strip_prefix(prefix) {
                        let name: String = rest
                            .chars()
                            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                            .collect();
                        if name.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                            return name;
                        }
                    }
                }
            }
            format!("React Component {}", idx + 1)
        }
        ArtifactKind::Markdown => {
            for line in body.lines().take(8) {
                if let Some(h) = line.trim().strip_prefix("# ") {
                    let h = h.trim();
                    if !h.is_empty() {
                        return h.to_string();
                    }
                }
            }
            format!("Document {}", idx + 1)
        }
        ArtifactKind::Pdf => format!("PDF Document {}", idx + 1),
        ArtifactKind::Video => format!("Video {}", idx + 1),
        ArtifactKind::Image => format!("Image {}", idx + 1),
        ArtifactKind::Binary => format!("File {}", idx + 1),
        ArtifactKind::Code => format!("Code Artifact {}", idx + 1),
    }
}

fn summarize_artifact(body: &str, kind: ArtifactKind) -> String {
    let lines = body.lines().count();
    match kind {
        ArtifactKind::Html => format!("Interactive HTML/CSS/JS document · {lines} lines"),
        ArtifactKind::Pdf => "PDF document".to_string(),
        ArtifactKind::Video => "Video recording".to_string(),
        ArtifactKind::Image => "Workspace image".to_string(),
        ArtifactKind::Binary => "Downloadable file".to_string(),
        ArtifactKind::Svg => format!("Scalable vector graphic · {lines} lines"),
        ArtifactKind::React => format!("Interactive React/JSX component · {lines} lines"),
        ArtifactKind::Mermaid => format!("Live Mermaid diagram · {lines} lines"),
        ArtifactKind::Markdown => format!("Markdown document · {lines} lines"),
        ArtifactKind::Code => format!("Source code artifact · {lines} lines"),
    }
}

/// Build a complete, self-contained HTML5 document for live WebView rendering of any artifact.
pub fn build_artifact_html_document(artifact: &ArtifactRecord, dark: bool) -> String {
    let content = artifact.content.as_deref().unwrap_or("");
    let (bg, fg, card, border) = if dark {
        ("#0e0e11", "#edeae6", "#18171d", "rgba(255,255,255,0.10)")
    } else {
        ("#f6f3ee", "#1e1d24", "#ffffff", "rgba(0,0,0,0.10)")
    };

    match artifact.kind {
        ArtifactKind::Html => {
            let lower = content.trim_start().to_ascii_lowercase();
            if lower.starts_with("<!doctype") || lower.starts_with("<html") {
                content.to_string()
            } else {
                format!(
                    r#"<!doctype html>
<html>
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>{title}</title>
<style>
  :root {{ color-scheme: {scheme}; }}
  * {{ box-sizing: border-box; }}
  body {{ margin: 0; padding: 20px; background: {bg}; color: {fg}; font: 14px/1.55 -apple-system, BlinkMacSystemFont, "Inter", system-ui, sans-serif; }}
</style>
</head>
<body>
{content}
</body>
</html>"#,
                    title = html_escape(&artifact.title),
                    scheme = if dark { "dark" } else { "light" },
                )
            }
        }
        ArtifactKind::Svg => format!(
            r#"<!doctype html>
<html>
<head>
<meta charset="utf-8" />
<title>{title}</title>
<style>
  html, body {{ margin: 0; width: 100%; height: 100%; background: {bg}; color: {fg}; display: grid; place-items: center; overflow: auto; }}
  .frame {{ padding: 24px; max-width: 100%; max-height: 100%; }}
  svg {{ max-width: 100%; height: auto; display: block; }}
</style>
</head>
<body><div class="frame">{content}</div></body>
</html>"#,
            title = html_escape(&artifact.title),
        ),
        ArtifactKind::React => {
            let escaped_code = serde_json::to_string(content).unwrap_or_else(|_| "\"\"".into());
            format!(
                r#"<!doctype html>
<html>
<head>
<meta charset="utf-8" />
<title>{title}</title>
<style>
  :root {{ color-scheme: {scheme}; }}
  body {{ margin: 0; padding: 20px; background: {bg}; color: {fg}; font: 14px/1.55 system-ui, sans-serif; }}
  pre {{ background: {card}; border: 1px solid {border}; border-radius: 10px; padding: 14px; overflow: auto; font: 12.5px/1.5 ui-monospace, monospace; }}
  .badge {{ display: inline-block; padding: 2px 8px; border-radius: 6px; background: rgba(157,115,255,0.18); color: #9d73ff; font-size: 11px; font-weight: 600; margin-bottom: 12px; }}
</style>
</head>
<body>
  <div id="root"></div>
  <script>
    const source = {escaped_code};
    const root = document.getElementById('root');
    root.innerHTML = '<div class="badge">React / JSX Artifact</div><pre></pre>';
    root.querySelector('pre').textContent = source;
  </script>
</body>
</html>"#,
                title = html_escape(&artifact.title),
                scheme = if dark { "dark" } else { "light" },
            )
        }
        ArtifactKind::Mermaid
        | ArtifactKind::Markdown
        | ArtifactKind::Code
        | ArtifactKind::Pdf
        | ArtifactKind::Video
        | ArtifactKind::Image
        | ArtifactKind::Binary => {
            let escaped = html_escape(content);
            format!(
                r#"<!doctype html>
<html>
<head>
<meta charset="utf-8" />
<title>{title}</title>
<style>
  :root {{ color-scheme: {scheme}; }}
  body {{ margin: 0; padding: 28px; background: {bg}; color: {fg}; font: 14.5px/1.65 -apple-system, BlinkMacSystemFont, "Inter", system-ui, sans-serif; max-width: 820px; margin-inline: auto; }}
  h1 {{ font-size: 22px; margin: 0 0 14px; letter-spacing: -0.02em; }}
  pre {{ background: {card}; border: 1px solid {border}; border-radius: 12px; padding: 16px; overflow: auto; white-space: pre-wrap; font: 13px/1.55 ui-monospace, monospace; }}
</style>
</head>
<body>
  <h1>{title}</h1>
  <pre>{escaped}</pre>
</body>
</html>"#,
                title = html_escape(&artifact.title),
                scheme = if dark { "dark" } else { "light" },
            )
        }
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{ToolCallStatus, ToolCallView};

    #[test]
    fn extracts_html_mermaid_and_written_file_artifacts_from_turn() {
        let mut turn = ChatTurn::assistant("t-art");
        turn.markdown = r#"Here is an interactive dashboard and diagram:

```html
<!doctype html>
<html><head><title>Metrics HUD</title></head><body><h1>Live Metrics</h1></body></html>
```

```mermaid
flowchart LR
  UI --> Server --> PTY
```
"#
        .to_string();
        let mut write_tool =
            ToolCallView::new("tc-1", "Write", ToolCallStatus::Completed, "Wrote app.svg");
        write_tool.file_path = Some("assets/diagram.svg".to_string());
        turn.tools.push(write_tool);

        let items = extract_turn_artifacts(&turn);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].kind, ArtifactKind::Html);
        assert_eq!(items[0].title, "Metrics HUD");
        assert_eq!(items[1].kind, ArtifactKind::Mermaid);
        assert_eq!(items[1].title, "Architecture Flowchart");
        assert_eq!(items[2].kind, ArtifactKind::Svg);
        assert_eq!(items[2].file_path.as_deref(), Some("assets/diagram.svg"));
    }

    #[test]
    fn builds_standalone_html_for_fragment_and_full_doc() {
        let frag = ArtifactRecord {
            id: "a1".into(),
            title: "Widget".into(),
            summary: String::new(),
            kind: ArtifactKind::Html,
            language: "html".into(),
            content: Some("<div>Hello</div>".into()),
            tags: Vec::new(),
            sources: Vec::new(),
            created_at: String::new(),
            file_path: None,
            origin: ArtifactOrigin::ConversationTurn {
                turn_id: "t1".into(),
                index: 0,
            },
            loading: false,
        };
        let doc = build_artifact_html_document(&frag, true);
        assert!(doc.starts_with("<!doctype html>"));
        assert!(doc.contains("<div>Hello</div>"));
    }
}

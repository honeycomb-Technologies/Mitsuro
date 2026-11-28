//! Read tool - Read file contents with dual line/byte bounds and streaming pagination.

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::fs::{self, File};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, BufReader, SeekFrom};

use crate::tools::registry::Tool;
use crate::tools::{parse_params, ToolContext, ToolResult};

/// Default maximum lines returned per read call.
const DEFAULT_READ_LINES: usize = 2_000;

/// Maximum UTF-8 bytes returned per read call (50 KB, matching Bash output cap).
const MAX_READ_BYTES: usize = 50_000;

/// File size threshold above which we skip counting total lines beyond the requested slice.
const FULL_LINE_COUNT_MAX_BYTES: u64 = 10 * 1024 * 1024;

/// Maximum bytes read for a single line when scanning a file (guards against giant minified files).
const MAX_SINGLE_LINE_SCAN_BYTES: usize = MAX_READ_BYTES * 2;

/// Maximum file size supported for inline multimodal image/PDF attachments (20 MB).
const MAX_MULTIMODAL_READ_BYTES: u64 = 20 * 1024 * 1024;

/// Maximum file size for exact newline counting ahead of a negative-offset tail slice.
const TAIL_EXACT_LINE_COUNT_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum number of file suggestions on not-found
const MAX_SUGGESTIONS: usize = 5;

pub struct ReadTool;

#[derive(Deserialize)]
struct Params {
    file_path: String,
    #[serde(default)]
    offset: Option<isize>,
    #[serde(default)]
    limit: Option<usize>,
}

struct ReadSliceResult {
    content: String,
    total_lines: usize,
    total_lines_exact: bool,
    lines_returned: usize,
    start_line: usize,
    bytes_returned: usize,
    truncated_by_bytes: bool,
    has_more: bool,
    file_size_bytes: u64,
}

#[async_trait]
impl Tool for ReadTool {
    fn name(&self) -> &str {
        "read"
    }

    fn description(&self) -> &str {
        "Read text files with dual line/byte bounds (default 2000 lines / 50KB, 1-indexed offset/limit pagination or negative offset to tail from EOF) or attach images/PDFs for multimodal inspection. Suggests similar filenames when not found."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "file_path": {
                    "type": "string",
                    "description": "The path to the file to read"
                },
                "offset": {
                    "type": "integer",
                    "description": "Line number to start reading from (1-indexed), or a negative value to read from the end of the file (e.g. -200 reads the last 200 lines)"
                },
                "limit": {
                    "type": "integer",
                    "description": "The number of lines to read"
                }
            },
            "required": ["file_path"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, params: Value, ctx: &ToolContext) -> ToolResult {
        let params = match parse_params::<Params>(params) {
            Ok(p) => p,
            Err(e) => return e,
        };

        // Resolve under the configured filesystem access policy.
        let path = match ctx.sandboxed_resolve(&params.file_path) {
            Ok(p) => p,
            Err(e) => {
                let fallback = ctx.resolve_path(&params.file_path);
                if !fallback.exists() {
                    let suggestions = find_suggestions(&params.file_path, ctx);
                    let mut msg = format!("File not found: {}", params.file_path);
                    if !suggestions.is_empty() {
                        msg.push_str("\n\nDid you mean:\n");
                        for s in &suggestions {
                            msg.push_str(&format!("  - {}\n", s));
                        }
                    }
                    return ToolResult::error(msg);
                }
                return ToolResult::error(e);
            }
        };

        if !path.is_file() {
            return ToolResult::error(format!("Path is not a file: {}", path.display()));
        }

        let canonical_path = match fs::canonicalize(&path).await {
            Ok(path) => path,
            Err(e) => return ToolResult::error(format!("Failed to resolve file path: {}", e)),
        };

        let metadata = match fs::metadata(&path).await {
            Ok(m) => m,
            Err(e) => return ToolResult::error(format!("Failed to read file metadata: {}", e)),
        };

        if crate::tools::image::is_supported_file(&path) {
            let size = metadata.len();
            let size_str = format_byte_size(size);
            ctx.record_file_observation(canonical_path);
            if size > MAX_MULTIMODAL_READ_BYTES {
                return ToolResult::error(format!(
                    "Media file too large to attach via read: {} ({}, max {})",
                    path.display(),
                    size_str,
                    format_byte_size(MAX_MULTIMODAL_READ_BYTES)
                ));
            }
            let load_path = path.clone();
            let loaded = match tokio::task::spawn_blocking(move || {
                crate::tools::image::load_from_path(&load_path)
            })
            .await
            {
                Ok(Ok(file)) => file,
                Ok(Err(error)) => {
                    return ToolResult::error(format!("Failed to load media file: {error}"))
                }
                Err(error) => {
                    return ToolResult::error(format!("Failed to load media file: {error}"))
                }
            };
            let media_type = match &loaded.content {
                crate::ai::types::Content::Image { image, .. } => {
                    image.media_type.as_deref().unwrap_or("image/png")
                }
                crate::ai::types::Content::Document { source } => source.media_type.as_str(),
                _ => "application/octet-stream",
            };
            return ToolResult::success_data(json!({
                "content": format!(
                    "Attached {} ({}, {}) for multimodal inspection.",
                    path.display(),
                    media_type,
                    size_str
                ),
                "media_type": media_type,
                "attached_multimodal": true,
                "total_lines": 0,
                "lines_returned": 0,
                "start_line": 1,
                "file_size_bytes": size
            }))
            .with_attachments(vec![loaded.content]);
        }

        let mut file = match File::open(&path).await {
            Ok(file) => file,
            Err(e) => return ToolResult::error(format!("Failed to read file: {}", e)),
        };

        let mut sniff = [0u8; 8192];
        let sniff_len = match file.read(&mut sniff).await {
            Ok(n) => n,
            Err(e) => return ToolResult::error(format!("Failed to read file: {}", e)),
        };

        if sniff[..sniff_len].contains(&0) {
            let size = metadata.len();
            let size_str = format_byte_size(size);
            let media_hint = if crate::tools::image::is_supported_file(&path) {
                " (image/document attachment)"
            } else {
                ""
            };
            ctx.record_file_observation(canonical_path);
            return ToolResult::success_data(json!({
                "content": format!("Binary file: {} ({}){}", path.display(), size_str, media_hint),
                "total_lines": 0,
                "lines_returned": 0,
                "start_line": 1,
                "file_size_bytes": size
            }));
        }

        if let Err(e) = file.seek(SeekFrom::Start(0)).await {
            return ToolResult::error(format!("Failed to read file: {}", e));
        }

        let limit = params.limit.unwrap_or(DEFAULT_READ_LINES);
        let slice = match params.offset {
            Some(neg) if neg < 0 => {
                let tail_lines = neg.unsigned_abs().max(1);
                match read_file_tail_slice(
                    file,
                    metadata.len(),
                    tail_lines,
                    limit,
                    MAX_READ_BYTES,
                    TAIL_EXACT_LINE_COUNT_MAX_BYTES,
                )
                .await
                {
                    Ok(slice) => slice,
                    Err(error) => return ToolResult::error(error),
                }
            }
            offset => {
                let start = offset.unwrap_or(1).max(0) as usize;
                let start = start.saturating_sub(1);
                match read_file_slice(
                    file,
                    metadata.len(),
                    start,
                    limit,
                    MAX_READ_BYTES,
                    FULL_LINE_COUNT_MAX_BYTES,
                )
                .await
                {
                    Ok(slice) => slice,
                    Err(error) => return ToolResult::error(error),
                }
            }
        };

        ctx.record_file_observation(canonical_path);

        let mut data = json!({
            "content": slice.content,
            "total_lines": slice.total_lines,
            "lines_returned": slice.lines_returned,
            "start_line": slice.start_line,
            "bytes_returned": slice.bytes_returned,
            "file_size_bytes": slice.file_size_bytes,
        });
        if !slice.total_lines_exact {
            data["total_lines_exact"] = json!(false);
        }
        if slice.truncated_by_bytes || slice.has_more {
            let next_offset = slice.start_line + slice.lines_returned;
            data["truncated"] = json!(true);
            data["has_more"] = json!(slice.has_more);
            data["next_offset"] = json!(next_offset);
            data["continuation_hint"] = if slice.truncated_by_bytes {
                json!(format!(
                    "Output capped at {} bytes (lines {}-{}). Call read with offset={} to continue.",
                    MAX_READ_BYTES,
                    slice.start_line,
                    slice.start_line + slice.lines_returned.saturating_sub(1),
                    next_offset
                ))
            } else {
                json!(format!(
                    "More lines remain after line {}. Call read with offset={} to continue.",
                    slice.start_line + slice.lines_returned.saturating_sub(1),
                    next_offset
                ))
            };
        }

        ToolResult::success_data(data)
    }
}

fn format_byte_size(size: u64) -> String {
    match size {
        0..1024 => format!("{} bytes", size),
        1024..1_048_576 => format!("{:.1} KB", size as f64 / 1024.0),
        _ => format!("{:.1} MB", size as f64 / 1_048_576.0),
    }
}

fn floor_char_boundary(text: &str, index: usize) -> usize {
    let mut boundary = index.min(text.len());
    while boundary > 0 && !text.is_char_boundary(boundary) {
        boundary -= 1;
    }
    boundary
}

async fn read_bounded_line(
    reader: &mut BufReader<File>,
    buf: &mut Vec<u8>,
) -> Result<(usize, bool), String> {
    buf.clear();
    let mut total_read = 0usize;
    let mut hit_eof_newline = false;
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|e| format!("Failed to read file: {e}"))?;
        if available.is_empty() {
            break;
        }
        let (consume, found_newline) = match available.iter().position(|&b| b == b'\n') {
            Some(pos) => (pos + 1, true),
            None => (available.len(), false),
        };
        if buf.len() < MAX_SINGLE_LINE_SCAN_BYTES {
            let remaining = MAX_SINGLE_LINE_SCAN_BYTES - buf.len();
            let copy_len = consume.min(remaining);
            buf.extend_from_slice(&available[..copy_len]);
        }
        reader.consume(consume);
        total_read = total_read.saturating_add(consume);
        if found_newline {
            hit_eof_newline = true;
            break;
        }
    }
    Ok((total_read, hit_eof_newline))
}

async fn read_file_slice(
    file: File,
    file_size_bytes: u64,
    start: usize,
    limit: usize,
    max_bytes: usize,
    full_count_max_bytes: u64,
) -> Result<ReadSliceResult, String> {
    let mut reader = BufReader::new(file);
    let mut line_buf = Vec::new();
    let mut line_index = 0usize;
    let mut collected = String::new();
    let mut lines_returned = 0usize;
    let mut truncated_by_bytes = false;
    let mut has_more = false;
    let mut total_lines_exact = true;

    loop {
        let (raw_len, _has_newline) = read_bounded_line(&mut reader, &mut line_buf).await?;
        if raw_len == 0 {
            break;
        }

        // Trim trailing \n and optional \r on buffered portion (only when full line fit in buffer).
        if raw_len <= MAX_SINGLE_LINE_SCAN_BYTES && line_buf.last() == Some(&b'\n') {
            line_buf.pop();
            if line_buf.last() == Some(&b'\r') {
                line_buf.pop();
            }
        }

        let in_window = line_index >= start && lines_returned < limit && !truncated_by_bytes;
        if in_window {
            let line_str = match std::str::from_utf8(&line_buf) {
                Ok(s) => s,
                Err(_) if raw_len > MAX_SINGLE_LINE_SCAN_BYTES => {
                    // Trimming at MAX_SINGLE_LINE_SCAN_BYTES may split a multi-byte UTF-8 char.
                    let valid_up_to = std::str::from_utf8(&line_buf)
                        .err()
                        .map(|e| e.valid_up_to())
                        .unwrap_or(0);
                    std::str::from_utf8(&line_buf[..valid_up_to])
                        .map_err(|e| format!("File is not valid UTF-8: {e}"))?
                }
                Err(e) => return Err(format!("File is not valid UTF-8: {e}")),
            };

            let separator_len = usize::from(!collected.is_empty());
            let line_was_oversized = raw_len > MAX_SINGLE_LINE_SCAN_BYTES;
            if collected.len() + separator_len + line_str.len() <= max_bytes && !line_was_oversized
            {
                if separator_len > 0 {
                    collected.push('\n');
                }
                collected.push_str(line_str);
                lines_returned += 1;
            } else if lines_returned == 0 {
                let cutoff = floor_char_boundary(line_str, max_bytes);
                collected.push_str(&line_str[..cutoff]);
                lines_returned = 1;
                truncated_by_bytes = true;
                has_more = true;
            } else {
                truncated_by_bytes = true;
                has_more = true;
            }
        } else if line_index >= start {
            has_more = true;
        }

        line_index += 1;

        // Avoid scanning hundreds of megabytes solely to count total_lines once we already have
        // our slice and know whether another line follows.
        if file_size_bytes > full_count_max_bytes
            && line_index > start
            && (lines_returned >= limit || truncated_by_bytes)
            && has_more
        {
            total_lines_exact = false;
            break;
        }
    }

    let total_lines = line_index;
    if total_lines == 0 && start == 0 {
        return Ok(ReadSliceResult {
            content: String::new(),
            total_lines: 0,
            total_lines_exact: true,
            lines_returned: 0,
            start_line: 1,
            bytes_returned: 0,
            truncated_by_bytes: false,
            has_more: false,
            file_size_bytes,
        });
    }

    if start >= total_lines {
        return Err(format!(
            "Start line {} is beyond file length ({})",
            start + 1,
            total_lines
        ));
    }

    let bytes_returned = collected.len();
    Ok(ReadSliceResult {
        content: collected,
        total_lines,
        total_lines_exact,
        lines_returned,
        start_line: start + 1,
        bytes_returned,
        truncated_by_bytes,
        has_more,
        file_size_bytes,
    })
}

async fn read_file_tail_slice(
    mut file: File,
    file_size_bytes: u64,
    tail_lines: usize,
    limit: usize,
    max_bytes: usize,
    exact_count_max_bytes: u64,
) -> Result<ReadSliceResult, String> {
    if file_size_bytes == 0 {
        return Ok(ReadSliceResult {
            content: String::new(),
            total_lines: 0,
            total_lines_exact: true,
            lines_returned: 0,
            start_line: 1,
            bytes_returned: 0,
            truncated_by_bytes: false,
            has_more: false,
            file_size_bytes: 0,
        });
    }

    const CHUNK_SIZE: usize = 64 * 1024;
    let mut scan_end = file_size_bytes;

    // Ignore a single trailing newline at EOF so it doesn't count as an extra empty line.
    if scan_end > 0 {
        file.seek(SeekFrom::Start(scan_end - 1))
            .await
            .map_err(|e| format!("Failed to read file: {e}"))?;
        let mut last = [0u8; 1];
        if file
            .read_exact(&mut last)
            .await
            .map_err(|e| format!("Failed to read file: {e}"))
            .is_ok()
            && last[0] == b'\n'
        {
            scan_end -= 1;
        }
    }

    let mut newlines_found = 0usize;
    let mut window_byte_offset = 0u64;
    let mut chunk = vec![0u8; CHUNK_SIZE];

    let mut pos = scan_end;
    'backward: while pos > 0 {
        let to_read = (pos as usize).min(CHUNK_SIZE);
        let chunk_start = pos - to_read as u64;
        file.seek(SeekFrom::Start(chunk_start))
            .await
            .map_err(|e| format!("Failed to read file: {e}"))?;
        file.read_exact(&mut chunk[..to_read])
            .await
            .map_err(|e| format!("Failed to read file: {e}"))?;

        for idx in (0..to_read).rev() {
            if chunk[idx] == b'\n' {
                newlines_found += 1;
                if newlines_found == tail_lines {
                    window_byte_offset = chunk_start + idx as u64 + 1;
                    break 'backward;
                }
            }
        }
        pos = chunk_start;
    }

    let (lines_before_window, total_lines_exact) = if window_byte_offset == 0 {
        (0usize, true)
    } else if file_size_bytes <= exact_count_max_bytes {
        file.seek(SeekFrom::Start(0))
            .await
            .map_err(|e| format!("Failed to read file: {e}"))?;
        let mut remaining = window_byte_offset;
        let mut count = 0usize;
        while remaining > 0 {
            let to_read = (remaining as usize).min(CHUNK_SIZE);
            file.read_exact(&mut chunk[..to_read])
                .await
                .map_err(|e| format!("Failed to read file: {e}"))?;
            count = count.saturating_add(chunk[..to_read].iter().filter(|&&b| b == b'\n').count());
            remaining -= to_read as u64;
        }
        (count, true)
    } else {
        (0usize, false)
    };

    file.seek(SeekFrom::Start(window_byte_offset))
        .await
        .map_err(|e| format!("Failed to read file: {e}"))?;

    let mut slice = read_file_slice(
        file,
        file_size_bytes.saturating_sub(window_byte_offset),
        0,
        limit,
        max_bytes,
        u64::MAX,
    )
    .await?;

    slice.file_size_bytes = file_size_bytes;
    slice.total_lines_exact = total_lines_exact && slice.total_lines_exact;
    if total_lines_exact {
        slice.start_line = lines_before_window + 1;
        slice.total_lines = lines_before_window.saturating_add(slice.total_lines);
    }
    Ok(slice)
}

/// Search for files with a similar name when the requested path is not found.
fn find_suggestions(file_path: &str, ctx: &ToolContext) -> Vec<String> {
    let path = std::path::Path::new(file_path);
    let filename = match path.file_name().and_then(|f| f.to_str()) {
        Some(f) => f,
        None => return Vec::new(),
    };

    let search_root = ctx
        .filesystem_access_root()
        .unwrap_or_else(|| ctx.working_dir.clone());

    let pattern = format!("**/{}", filename);
    let full_pattern = format!("{}/{}", search_root.display(), pattern);

    let mut suggestions = Vec::new();
    let matches = glob::glob(&full_pattern).ok();

    if let Some(paths) = matches {
        for entry in paths.flatten() {
            suggestions.push(entry.display().to_string());
            if suggestions.len() >= MAX_SUGGESTIONS {
                break;
            }
        }
    }

    suggestions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn successful_read_records_canonical_file_observation() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let file_path = temp_dir.path().join("sample.txt");
        fs::write(&file_path, "hello\nworld\n")
            .await
            .expect("test file should write");
        let canonical = file_path
            .canonicalize()
            .expect("test file should canonicalize");
        let ctx = ToolContext {
            working_dir: temp_dir.path().to_path_buf(),
            ..Default::default()
        };

        let result = ReadTool
            .execute(
                json!({
                    "file_path": file_path.display().to_string(),
                    "limit": 1,
                }),
                &ctx,
            )
            .await;

        assert!(!result.is_error, "unexpected read error: {}", result.output);
        assert!(ctx.has_file_observation(&canonical));
        assert_eq!(ctx.observed_files_snapshot(), vec![canonical]);
    }

    #[tokio::test]
    async fn failed_read_does_not_record_observation() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let missing = temp_dir.path().join("missing.txt");
        let ctx = ToolContext {
            working_dir: temp_dir.path().to_path_buf(),
            ..Default::default()
        };

        let result = ReadTool
            .execute(json!({ "file_path": missing.display().to_string() }), &ctx)
            .await;

        assert!(result.is_error);
        assert!(ctx.observed_files_snapshot().is_empty());
    }

    #[tokio::test]
    async fn empty_file_read_succeeds_and_records_observation() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let empty = temp_dir.path().join("empty.txt");
        fs::write(&empty, "").await.expect("empty file");
        let canonical = empty.canonicalize().expect("canonical");
        let ctx = ToolContext {
            working_dir: temp_dir.path().to_path_buf(),
            ..Default::default()
        };

        let result = ReadTool
            .execute(json!({ "file_path": empty.display().to_string() }), &ctx)
            .await;

        assert!(!result.is_error, "unexpected error: {}", result.output);
        assert!(ctx.has_file_observation(&canonical));
    }

    #[tokio::test]
    async fn single_line_minified_file_is_capped_at_max_read_bytes() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let minified = temp_dir.path().join("bundle.min.js");
        let body = "x".repeat(MAX_READ_BYTES * 3);
        fs::write(&minified, &body).await.expect("minified file");
        let ctx = ToolContext {
            working_dir: temp_dir.path().to_path_buf(),
            ..Default::default()
        };

        let result = ReadTool
            .execute(json!({ "file_path": minified.display().to_string() }), &ctx)
            .await;

        assert!(!result.is_error, "unexpected error: {}", result.output);
        let envelope: Value = serde_json::from_str(&result.output).expect("valid envelope");
        let content = envelope["data"]["content"].as_str().expect("content");
        assert!(content.len() <= MAX_READ_BYTES);
        assert_eq!(envelope["data"]["truncated"], json!(true));
        assert_eq!(envelope["data"]["lines_returned"], json!(1));
        assert!(envelope["data"]["continuation_hint"]
            .as_str()
            .is_some_and(|hint| hint.contains("offset=2")));
    }

    #[tokio::test]
    async fn multiline_file_hitting_byte_cap_reports_accurate_next_offset() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let log_path = temp_dir.path().join("wide.log");
        let line = "a".repeat(1_000);
        let body = (0..100)
            .map(|_| line.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&log_path, &body).await.expect("log file");
        let ctx = ToolContext {
            working_dir: temp_dir.path().to_path_buf(),
            ..Default::default()
        };

        let result = ReadTool
            .execute(
                json!({
                    "file_path": log_path.display().to_string(),
                    "offset": 1,
                    "limit": 200
                }),
                &ctx,
            )
            .await;

        assert!(!result.is_error, "unexpected error: {}", result.output);
        let envelope: Value = serde_json::from_str(&result.output).expect("valid envelope");
        let returned = envelope["data"]["lines_returned"].as_u64().unwrap();
        let next_offset = envelope["data"]["next_offset"].as_u64().unwrap();
        assert!(returned > 0 && returned < 100);
        assert_eq!(next_offset, 1 + returned);
        assert_eq!(envelope["data"]["truncated"], json!(true));
        assert_eq!(envelope["data"]["total_lines"], json!(100));
    }

    #[tokio::test]
    async fn streaming_slice_paginates_files_above_full_count_threshold() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let big = temp_dir.path().join("huge.log");
        let body = (1..=200)
            .map(|i| format!("line-{i:04}-payload"))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&big, &body).await.expect("huge file");
        let metadata = fs::metadata(&big).await.expect("metadata");
        let file = File::open(&big).await.expect("open");

        // Force streaming mode by passing a tiny full_count_max_bytes threshold.
        let slice = read_file_slice(file, metadata.len(), 9, 5, MAX_READ_BYTES, 128)
            .await
            .expect("streaming slice should succeed");

        assert_eq!(slice.start_line, 10);
        assert_eq!(slice.lines_returned, 5);
        assert!(slice.has_more);
        assert!(!slice.total_lines_exact);
        assert!(slice.content.contains("line-0010-payload"));
        assert!(slice.content.contains("line-0014-payload"));
    }

    #[tokio::test]
    async fn image_file_read_attaches_multimodal_image_content() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let img_path = temp_dir.path().join("pixel.png");
        // Minimal valid PNG signature + header bytes.
        let png_bytes: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D,
        ];
        fs::write(&img_path, png_bytes).await.expect("png file");
        let ctx = ToolContext {
            working_dir: temp_dir.path().to_path_buf(),
            ..Default::default()
        };

        let result = ReadTool
            .execute(json!({ "file_path": img_path.display().to_string() }), &ctx)
            .await;

        assert!(!result.is_error, "unexpected error: {}", result.output);
        let envelope: Value = serde_json::from_str(&result.output).expect("valid envelope");
        assert_eq!(envelope["data"]["attached_multimodal"], json!(true));
        assert_eq!(envelope["data"]["media_type"], json!("image/png"));
        assert_eq!(result.attachments.len(), 1);
        match &result.attachments[0] {
            crate::ai::types::Content::Image { image, .. } => {
                assert_eq!(image.media_type.as_deref(), Some("image/png"));
                assert!(image.base64.as_deref().is_some_and(|b| !b.is_empty()));
            }
            other => panic!("expected Content::Image attachment, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn negative_offset_tails_from_end_with_exact_line_numbers() {
        let temp_dir = tempfile::TempDir::new().expect("temp dir should create");
        let log_path = temp_dir.path().join("service.log");
        let body = (1..=500)
            .map(|i| format!("log-line-{i:04}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        fs::write(&log_path, &body).await.expect("log file");
        let ctx = ToolContext {
            working_dir: temp_dir.path().to_path_buf(),
            ..Default::default()
        };

        let result = ReadTool
            .execute(
                json!({
                    "file_path": log_path.display().to_string(),
                    "offset": -5
                }),
                &ctx,
            )
            .await;

        assert!(!result.is_error, "unexpected error: {}", result.output);
        let envelope: Value = serde_json::from_str(&result.output).expect("valid envelope");
        assert_eq!(envelope["data"]["start_line"], json!(496));
        assert_eq!(envelope["data"]["lines_returned"], json!(5));
        assert_eq!(envelope["data"]["total_lines"], json!(500));
        let content = envelope["data"]["content"].as_str().expect("content");
        assert!(content.starts_with("log-line-0496\n"));
        assert!(content.ends_with("log-line-0500"));

        // Negative offset larger than file returns entire file from line 1.
        let all = ReadTool
            .execute(
                json!({
                    "file_path": log_path.display().to_string(),
                    "offset": -2000,
                    "limit": 3
                }),
                &ctx,
            )
            .await;
        assert!(!all.is_error, "unexpected error: {}", all.output);
        let all_env: Value = serde_json::from_str(&all.output).expect("valid envelope");
        assert_eq!(all_env["data"]["start_line"], json!(1));
        assert_eq!(all_env["data"]["lines_returned"], json!(3));
        assert_eq!(all_env["data"]["has_more"], json!(true));
    }
}

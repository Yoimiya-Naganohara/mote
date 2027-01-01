//! Multimodal message content blocks with inline/artifact media storage.
//!
//! Text-only messages remain plain strings in session JSONL. Media blocks store
//! small payloads inline as base64 and larger payloads under
//! `<home>/artifacts/media/`, resolved on demand for provider requests.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static MEDIA_COUNTER: AtomicU64 = AtomicU64::new(0);

type MediaFields<'a> = (&'a str, Option<&'a str>, Option<&'a str>, Option<&'a str>);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Image {
        #[serde(default)]
        mime_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        artifact: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    Audio {
        #[serde(default)]
        mime_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        artifact: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    File {
        #[serde(default)]
        mime_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        artifact: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
}

impl ContentBlock {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }

    pub fn image(mime_type: impl Into<String>, data: impl Into<String>) -> Self {
        Self::Image {
            mime_type: mime_type.into(),
            data: Some(data.into()),
            artifact: None,
            name: None,
        }
    }

    pub fn audio(mime_type: impl Into<String>, data: impl Into<String>) -> Self {
        Self::Audio {
            mime_type: mime_type.into(),
            data: Some(data.into()),
            artifact: None,
            name: None,
        }
    }

    pub fn file(mime_type: impl Into<String>, data: impl Into<String>) -> Self {
        Self::File {
            mime_type: mime_type.into(),
            data: Some(data.into()),
            artifact: None,
            name: None,
        }
    }

    pub fn is_text(&self) -> bool {
        matches!(self, Self::Text { .. })
    }

    pub fn is_media(&self) -> bool {
        !self.is_text()
    }

    fn fields(&self) -> Option<MediaFields<'_>> {
        match self {
            Self::Text { .. } => None,
            Self::Image {
                mime_type,
                data,
                artifact,
                name,
            }
            | Self::Audio {
                mime_type,
                data,
                artifact,
                name,
            }
            | Self::File {
                mime_type,
                data,
                artifact,
                name,
            } => Some((
                mime_type,
                data.as_deref(),
                artifact.as_deref(),
                name.as_deref(),
            )),
        }
    }

    fn with_resolved_source(
        self,
        mime_type: String,
        data: Option<String>,
        artifact: Option<String>,
    ) -> Self {
        match self {
            Self::Text { .. } => self,
            Self::Image { name, .. } => Self::Image {
                mime_type,
                data,
                artifact,
                name,
            },
            Self::Audio { name, .. } => Self::Audio {
                mime_type,
                data,
                artifact,
                name,
            },
            Self::File { name, .. } => Self::File {
                mime_type,
                data,
                artifact,
                name,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedMedia {
    pub mime_type: String,
    pub bytes: Vec<u8>,
    pub name: Option<String>,
}

/// Normalize incoming media blocks: decode inline base64, enforce optional
/// total-size limits, and offload payloads larger than `inline_threshold` bytes
/// to `<home>/artifacts/media/`.
pub fn normalize_media_blocks(
    home: &Path,
    inline_threshold: usize,
    max_bytes: usize,
    blocks: Vec<ContentBlock>,
) -> Result<Vec<ContentBlock>, String> {
    blocks
        .into_iter()
        .map(|block| normalize_media_block(home, inline_threshold, max_bytes, block))
        .collect()
}

fn normalize_media_block(
    home: &Path,
    inline_threshold: usize,
    max_bytes: usize,
    block: ContentBlock,
) -> Result<ContentBlock, String> {
    let Some((mime_type, data, artifact, _name)) = block.fields() else {
        return match block {
            ContentBlock::Text { text } if text.trim().is_empty() => {
                Err(String::from("text content block must not be empty"))
            }
            other => Ok(other),
        };
    };
    let mime_type = mime_type.to_owned();
    let data = data.map(str::to_owned);
    let artifact = artifact.map(str::to_owned);
    if let Some(artifact) = artifact {
        if data.is_some() {
            return Err(String::from(
                "media block must specify either data or artifact, not both",
            ));
        }
        validate_artifact_path(&artifact)?;
        return Ok(block.with_resolved_source(mime_type, None, Some(artifact)));
    }
    let Some(data) = data else {
        return Err(String::from("media block requires data or artifact"));
    };
    let (parsed_mime, payload) = split_data_url(&data);
    let mime = if mime_type.trim().is_empty() {
        parsed_mime.unwrap_or_default()
    } else {
        mime_type
    };
    let bytes = STANDARD
        .decode(payload.trim())
        .map_err(|error| format!("invalid base64 media data: {error}"))?;
    if max_bytes > 0 && bytes.len() > max_bytes {
        return Err(format!(
            "media block exceeds max_media_bytes ({} > {max_bytes})",
            bytes.len()
        ));
    }
    if inline_threshold > 0 && bytes.len() > inline_threshold {
        let artifact = write_media_artifact(home, &mime, &bytes)?;
        return Ok(block.with_resolved_source(mime, None, Some(artifact)));
    }
    let normalized = STANDARD.encode(&bytes);
    Ok(block.with_resolved_source(mime, Some(normalized), None))
}

fn split_data_url(data: &str) -> (Option<String>, &str) {
    let trimmed = data.trim();
    if let Some(rest) = trimmed.strip_prefix("data:")
        && let Some((meta, payload)) = rest.split_once(',')
    {
        let mime = meta
            .split(';')
            .next()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        return (mime, payload);
    }
    (None, trimmed)
}

fn write_media_artifact(home: &Path, mime_type: &str, bytes: &[u8]) -> Result<String, String> {
    let dir = home.join("artifacts").join("media");
    fs::create_dir_all(&dir).map_err(|error| format!("create {}: {error}", dir.display()))?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    let count = MEDIA_COUNTER.fetch_add(1, Ordering::Relaxed);
    let extension = extension_for_mime(mime_type);
    let filename = format!("{nanos:x}-{count:x}.{extension}");
    let path = dir.join(&filename);
    fs::write(&path, bytes).map_err(|error| format!("write {}: {error}", path.display()))?;
    Ok(format!("artifacts/media/{filename}"))
}

fn extension_for_mime(mime_type: &str) -> &'static str {
    let mime = mime_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match mime.as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/svg+xml" => "svg",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/ogg" => "ogg",
        "audio/flac" => "flac",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "application/pdf" => "pdf",
        _ => "bin",
    }
}

fn audio_format(mime_type: &str) -> &'static str {
    match extension_for_mime(mime_type) {
        "mp3" => "mp3",
        _ => "wav",
    }
}

fn validate_artifact_path(artifact: &str) -> Result<(), String> {
    let path = Path::new(artifact);
    if artifact.trim().is_empty() || path.is_absolute() {
        return Err(format!("invalid media artifact path `{artifact}`"));
    }
    let mut components = path.components();
    let valid = matches!(
        (
            components.next(),
            components.next(),
            components.next(),
            components.next()
        ),
        (
            Some(Component::Normal(first)),
            Some(Component::Normal(second)),
            Some(Component::Normal(name)),
            None
        ) if first == "artifacts" && second == "media" && !name.is_empty()
    );
    if !valid {
        return Err(format!("invalid media artifact path `{artifact}`"));
    }
    Ok(())
}

fn artifact_file(home: &Path, artifact: &str) -> Result<PathBuf, String> {
    validate_artifact_path(artifact)?;
    let media_dir = home.join("artifacts").join("media");
    let path = home.join(artifact);
    let canonical_dir = fs::canonicalize(&media_dir)
        .map_err(|error| format!("resolve {}: {error}", media_dir.display()))?;
    let canonical_path =
        fs::canonicalize(&path).map_err(|error| format!("resolve {}: {error}", path.display()))?;
    if canonical_path.parent() != Some(canonical_dir.as_path()) {
        return Err(format!("invalid media artifact path `{artifact}`"));
    }
    Ok(canonical_path)
}

/// Resolve a media block to its MIME type and raw bytes.
pub fn resolve_media(block: &ContentBlock, home: &Path) -> Result<Option<ResolvedMedia>, String> {
    let Some((mime_type, data, artifact, name)) = block.fields() else {
        return Ok(None);
    };
    let (mime, bytes) = if let Some(data) = data {
        let (parsed_mime, payload) = split_data_url(data);
        let mime = if mime_type.trim().is_empty() {
            parsed_mime.unwrap_or_default()
        } else {
            mime_type.to_owned()
        };
        let bytes = STANDARD
            .decode(payload.trim())
            .map_err(|error| format!("invalid base64 media data: {error}"))?;
        (mime, bytes)
    } else if let Some(artifact) = artifact {
        let path = artifact_file(home, artifact)?;
        let bytes = fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
        (mime_type.to_owned(), bytes)
    } else {
        return Err(String::from("media block requires data or artifact"));
    };
    Ok(Some(ResolvedMedia {
        mime_type: mime,
        bytes,
        name: name.map(str::to_owned),
    }))
}

/// Convert a content block to an OpenAI-compatible Chat Completions content part.
pub fn block_to_openai(block: &ContentBlock, home: &Path) -> Result<Value, String> {
    match block {
        ContentBlock::Text { text } => Ok(json!({ "type": "text", "text": text })),
        ContentBlock::Image { .. } => {
            let media =
                resolve_media(block, home)?.ok_or_else(|| String::from("expected media block"))?;
            let encoded = STANDARD.encode(&media.bytes);
            Ok(json!({
                "type": "image_url",
                "image_url": {
                    "url": format!("data:{};base64,{encoded}", media.mime_type)
                }
            }))
        }
        ContentBlock::Audio { .. } => {
            let media =
                resolve_media(block, home)?.ok_or_else(|| String::from("expected media block"))?;
            let encoded = STANDARD.encode(&media.bytes);
            Ok(json!({
                "type": "input_audio",
                "input_audio": {
                    "data": encoded,
                    "format": audio_format(&media.mime_type)
                }
            }))
        }
        ContentBlock::File { .. } => {
            let media =
                resolve_media(block, home)?.ok_or_else(|| String::from("expected media block"))?;
            let encoded = STANDARD.encode(&media.bytes);
            let filename = media
                .name
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| format!("attachment.{}", extension_for_mime(&media.mime_type)));
            Ok(json!({
                "type": "file",
                "file": {
                    "filename": filename,
                    "file_data": format!("data:{};base64,{encoded}", media.mime_type)
                }
            }))
        }
    }
}

/// Parse an optional tool-result envelope: `{"mote_content":[ContentBlock...]}`.
/// Text blocks become the message text; image/audio/file blocks become media.
pub fn parse_tool_content_envelope(
    raw: &str,
) -> Result<Option<(String, Vec<ContentBlock>)>, String> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('{') || !trimmed.contains("\"mote_content\"") {
        return Ok(None);
    }
    let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
        return Ok(None);
    };
    let Some(blocks) = value.get("mote_content") else {
        return Ok(None);
    };
    let blocks: Vec<ContentBlock> = serde_json::from_value(blocks.clone())
        .map_err(|error| format!("invalid mote_content: {error}"))?;
    let mut texts = Vec::new();
    let mut media = Vec::new();
    for block in blocks {
        match block {
            ContentBlock::Text { text } => {
                if !text.trim().is_empty() {
                    texts.push(text);
                }
            }
            other => media.push(other),
        }
    }
    Ok(Some((texts.join("\n"), media)))
}

/// Encode a tool result with media blocks as a `mote_content` envelope.
pub fn encode_tool_content(text: &str, media: Vec<ContentBlock>) -> String {
    let mut blocks = Vec::with_capacity(media.len() + 1);
    if !text.is_empty() {
        blocks.push(ContentBlock::Text {
            text: text.to_owned(),
        });
    }
    blocks.extend(media);
    json!({ "mote_content": blocks }).to_string()
}

/// Convert all content blocks of a message to OpenAI-compatible parts. Text is
/// taken from the message `content` field when present.
pub fn blocks_to_openai(
    content: Option<&str>,
    blocks: &[ContentBlock],
    home: &Path,
) -> Result<Vec<Value>, String> {
    let mut parts = Vec::new();
    if let Some(text) = content
        && !text.is_empty()
    {
        parts.push(json!({ "type": "text", "text": text }));
    }
    for block in blocks {
        parts.push(block_to_openai(block, home)?);
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    fn temp_home(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "mote-content-{name}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).expect("temp home");
        dir
    }

    #[test]
    fn inline_image_normalizes_and_converts_to_openai() {
        let home = temp_home("inline");
        let raw = b"hello-image";
        let data = format!("data:image/png;base64,{}", STANDARD.encode(raw));
        let block = ContentBlock::image("image/png", data);
        let blocks = normalize_media_blocks(&home, 1024, 0, vec![block]).expect("normalize");
        let ContentBlock::Image { data, artifact, .. } = &blocks[0] else {
            panic!("expected image block");
        };
        assert!(data.is_some());
        assert!(artifact.is_none());
        let part = block_to_openai(&blocks[0], &home).expect("openai");
        assert_eq!(part["type"], "image_url");
        assert_eq!(
            part["image_url"]["url"],
            format!("data:image/png;base64,{}", STANDARD.encode(raw))
        );
        let _ = fs::remove_dir_all(home);
    }

    #[test]
    fn large_media_is_offloaded_to_artifacts_and_resolves() {
        let home = temp_home("artifact");
        let raw = vec![7u8; 64];
        let block = ContentBlock::audio("audio/wav", STANDARD.encode(&raw));
        let blocks = normalize_media_blocks(&home, 16, 0, vec![block]).expect("normalize");
        let ContentBlock::Audio { data, artifact, .. } = &blocks[0] else {
            panic!("expected audio block");
        };
        assert!(data.is_none());
        let artifact = artifact.as_deref().expect("artifact path");
        assert!(artifact.starts_with("artifacts/media/"));
        assert!(artifact.ends_with(".wav"));
        assert!(home.join(artifact).is_file());
        let resolved = resolve_media(&blocks[0], &home)
            .expect("resolve")
            .expect("media");
        assert_eq!(resolved.bytes, raw);
        assert_eq!(resolved.mime_type, "audio/wav");
        let part = block_to_openai(&blocks[0], &home).expect("openai");
        assert_eq!(part["type"], "input_audio");
        assert_eq!(part["input_audio"]["format"], "wav");
        let _ = fs::remove_dir_all(home);
    }

    #[test]
    fn max_media_bytes_rejects_oversized_inline_payload() {
        let home = temp_home("limit");
        let block = ContentBlock::file("application/pdf", STANDARD.encode(vec![1u8; 32]));
        let error = normalize_media_blocks(&home, 0, 16, vec![block]).expect_err("should reject");
        assert!(error.contains("max_media_bytes"), "{error}");
        let _ = fs::remove_dir_all(home);
    }

    #[test]
    fn rejects_artifact_path_traversal_and_outside_media_dir() {
        let home = temp_home("artifact-path");
        for artifact in [
            "../escape.png",
            "config.json",
            "sessions/s1.jsonl",
            "artifacts/other.png",
        ] {
            let error = normalize_media_blocks(
                &home,
                0,
                0,
                vec![ContentBlock::Image {
                    mime_type: String::from("image/png"),
                    data: None,
                    artifact: Some(artifact.to_owned()),
                    name: None,
                }],
            )
            .expect_err("invalid artifact path must fail");
            assert!(
                error.contains("invalid media artifact path"),
                "{artifact}: {error}"
            );
        }
        let valid = normalize_media_blocks(
            &home,
            0,
            0,
            vec![ContentBlock::Image {
                mime_type: String::from("image/png"),
                data: None,
                artifact: Some(String::from("artifacts/media/demo.png")),
                name: None,
            }],
        )
        .expect("valid artifact path");
        assert_eq!(valid.len(), 1);
        let _ = fs::remove_dir_all(home);
    }

    #[test]
    fn tool_content_envelope_round_trips_text_and_media() {
        let raw = encode_tool_content(
            "read ok",
            vec![ContentBlock::image("image/png", "aGVsbG8=")],
        );
        let (text, media) = parse_tool_content_envelope(&raw)
            .expect("parse")
            .expect("envelope");
        assert_eq!(text, "read ok");
        assert_eq!(media.len(), 1);
        assert!(
            !parse_tool_content_envelope("{\"ok\":true}")
                .expect("plain json")
                .is_some()
        );
        let invalid =
            parse_tool_content_envelope(r#"{"mote_content":"bad"}"#).expect_err("invalid");
        assert!(invalid.contains("invalid mote_content"), "{invalid}");
    }

    #[test]
    fn blocks_to_openai_combines_text_and_file() {
        let home = temp_home("file");
        let blocks = vec![ContentBlock::file(
            "video/mp4",
            STANDARD.encode(b"video-bytes"),
        )];
        let parts = blocks_to_openai(Some("describe this"), &blocks, &home).expect("parts");
        assert_eq!(parts[0]["type"], "text");
        assert_eq!(parts[0]["text"], "describe this");
        assert_eq!(parts[1]["type"], "file");
        assert_eq!(parts[1]["file"]["filename"], "attachment.mp4");
        assert!(
            parts[1]["file"]["file_data"]
                .as_str()
                .expect("file data")
                .starts_with("data:video/mp4;base64,")
        );
        let _ = fs::remove_dir_all(home);
    }
}

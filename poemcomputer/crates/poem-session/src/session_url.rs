//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：session_url.rs
//! 作者：JensenLi
//! 时间：2026/6

use poem_protocol::SessionId;
use url::Url;

/// 解析后的恢复标识符，对应 TS `utils/sessionUrl.ts`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSessionIdentifier {
    pub session_id: SessionId,
    pub ingress_url: Option<String>,
    pub is_url: bool,
    pub jsonl_file: Option<String>,
    pub is_jsonl_file: bool,
}

/// 按照 TS `parseSessionIdentifier()` 的逻辑解析恢复标识符。
///
/// `.jsonl` 路径在 URL 解析之前识别，因为 Windows 绝对路径
/// 如 `C:\path\session.jsonl` 会被误判为 scheme 为 `c` 的 URL。
pub fn parse_session_identifier(resume_identifier: &str) -> Option<ParsedSessionIdentifier> {
    if resume_identifier.to_lowercase().ends_with(".jsonl") {
        return Some(ParsedSessionIdentifier {
            session_id: random_session_id(),
            ingress_url: None,
            is_url: false,
            jsonl_file: Some(resume_identifier.to_string()),
            is_jsonl_file: true,
        });
    }

    if is_uuid_like(resume_identifier) {
        return Some(ParsedSessionIdentifier {
            session_id: SessionId::new(resume_identifier).ok()?,
            ingress_url: None,
            is_url: false,
            jsonl_file: None,
            is_jsonl_file: false,
        });
    }

    let url = Url::parse(resume_identifier).ok()?;
    Some(ParsedSessionIdentifier {
        session_id: random_session_id(),
        ingress_url: Some(url.to_string()),
        is_url: true,
        jsonl_file: None,
        is_jsonl_file: false,
    })
}

fn random_session_id() -> SessionId {
    SessionId::generated()
}

fn is_uuid_like(value: &str) -> bool {
    uuid::Uuid::parse_str(value).is_ok()
}

#[cfg(test)]
mod tests {
    use super::parse_session_identifier;

    const SESSION_ID: &str = "550e8400-e29b-41d4-a716-446655440000";

    #[test]
    fn parses_plain_uuid_as_session_id() {
        let parsed = parse_session_identifier(SESSION_ID).expect("parsed uuid");

        assert_eq!(parsed.session_id.as_str(), SESSION_ID);
        assert!(!parsed.is_url);
        assert!(!parsed.is_jsonl_file);
        assert_eq!(parsed.ingress_url, None);
        assert_eq!(parsed.jsonl_file, None);
    }

    #[test]
    fn parses_jsonl_path_before_url_for_windows_paths() {
        let parsed = parse_session_identifier(r"C:\Users\me\.poem\projects\repo\session.jsonl")
            .expect("parsed jsonl");

        assert!(!parsed.is_url);
        assert!(parsed.is_jsonl_file);
        assert_eq!(
            parsed.jsonl_file.as_deref(),
            Some(r"C:\Users\me\.poem\projects\repo\session.jsonl")
        );
        assert_ne!(parsed.session_id.as_str(), "");
    }

    #[test]
    fn parses_jsonl_suffix_case_insensitively() {
        let parsed = parse_session_identifier("D:/repo/session.JSONL").expect("parsed jsonl");

        assert!(parsed.is_jsonl_file);
        assert_eq!(parsed.jsonl_file.as_deref(), Some("D:/repo/session.JSONL"));
    }

    #[test]
    fn parses_url_as_ingress_url_with_generated_session_id() {
        let parsed =
            parse_session_identifier("https://api.example.test/v1/session_ingress/session/abc")
                .expect("parsed url");

        assert!(parsed.is_url);
        assert!(!parsed.is_jsonl_file);
        assert_eq!(
            parsed.ingress_url.as_deref(),
            Some("https://api.example.test/v1/session_ingress/session/abc")
        );
        assert_ne!(parsed.session_id.as_str(), SESSION_ID);
    }

    #[test]
    fn rejects_non_uuid_non_url_non_jsonl() {
        assert!(parse_session_identifier("not a session").is_none());
    }
}

/// Local references carry a validated ID and an encoded workspace, never an arbitrary file path.
pub fn build_local_session_link(session_id: &str, workspace: &str) -> Result<String, String> {
    validate_local_id(session_id)?;
    let mut url =
        Url::parse(&format!("poemai://sessions/{session_id}")).map_err(|e| e.to_string())?;
    url.query_pairs_mut().append_pair("workspace", workspace);
    Ok(url.to_string())
}

pub fn parse_local_session_link(value: &str) -> Result<(String, std::path::PathBuf), String> {
    let raw_path = value
        .split('?')
        .next()
        .unwrap_or(value)
        .to_ascii_lowercase();
    if raw_path.contains("/../")
        || raw_path.contains("/./")
        || raw_path.contains("%2e")
        || raw_path.contains('\\')
    {
        return Err("invalid local session path".into());
    }
    let url = Url::parse(value).map_err(|e| e.to_string())?;
    if url.scheme() != "poemai" || url.host_str() != Some("sessions") {
        return Err("not a local session link".into());
    }
    let id = url.path().trim_start_matches('/');
    validate_local_id(id)?;
    let workspace = url
        .query_pairs()
        .find(|(key, _)| key == "workspace")
        .map(|(_, v)| std::path::PathBuf::from(v.as_ref()))
        .ok_or("missing workspace")?;
    if !workspace.is_absolute() {
        return Err("workspace must be absolute".into());
    }
    Ok((id.into(), workspace))
}

#[cfg(test)]
mod local_reference_tests {
    use super::*;
    #[test]
    fn local_link_roundtrips_unicode_and_rejects_paths_as_ids() {
        let workspace = std::env::temp_dir().join("工作 区 & memory");
        let id = "550e8400-e29b-41d4-a716-446655440000";
        let link = build_local_session_link(id, workspace.to_str().unwrap()).unwrap();
        let (actual, root) = parse_local_session_link(&link).unwrap();
        assert_eq!(actual, id);
        assert_eq!(root, workspace);
        assert!(parse_local_session_link("poemai://sessions/../secrets?workspace=C:/").is_err());
        assert!(
            parse_local_session_link(
                "https://sessions/550e8400-e29b-41d4-a716-446655440000?workspace=C:/"
            )
            .is_err()
        );
    }
}

fn validate_local_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 128
        || id.contains("..")
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return Err("invalid local session ID".into());
    }
    Ok(())
}

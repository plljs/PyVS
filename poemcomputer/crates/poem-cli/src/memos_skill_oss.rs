//! Scoped real OSS skill-object publication using SDK-v2 V4 authentication.
use crate::memos_reader_factory::ReaderBinding;
use poem_api::memos_oss::{Credentials, OssClient};
use poem_i18n::{t, t_with_params};
use serde_json::Value;
use std::collections::BTreeMap;
pub struct OssRepository {
    client: OssClient,
    prefix: String,
    user: String,
}
#[derive(Clone, Debug)]
pub(crate) struct OssPublication {
    pub url: String,
    pub object_key: String,
    pub filename: String,
}
impl OssPublication {
    pub(crate) fn locator(&self) -> Value {
        serde_json::json!({"url":self.url,"object_key":self.object_key,"filename":self.filename,"publish_protocol":"oss-intent-v1"})
    }
}
impl OssRepository {
    pub fn from_binding(
        binding: &ReaderBinding,
        workspace: &str,
        cube: &str,
        user: &str,
    ) -> Result<Self, String> {
        Self::from_binding_with_environment(
            binding,
            workspace,
            cube,
            user,
            &std::env::vars().collect(),
        )
    }
    pub fn from_binding_with_environment(
        binding: &ReaderBinding,
        workspace: &str,
        cube: &str,
        user: &str,
        environment: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let value = binding
            .config
            .as_ref()
            .ok_or_else(|| t("cli.memosSkillOss.readerConfigRequired"))?
            .to_value();
        Self::from_configuration(&binding.context, &value, workspace, cube, user, environment)
    }
    pub fn from_context_with_environment(
        context: &crate::CliContext,
        workspace: &str,
        cube: &str,
        user: &str,
        environment: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let value = context
            .runtime_config
            .project
            .legacy_extra
            .get("memoryReader")
            .ok_or_else(|| t("cli.memosSkillOss.readerConfigRequired"))?;
        Self::from_configuration(context, value, workspace, cube, user, environment)
    }
    fn from_configuration(
        context: &crate::CliContext,
        value: &Value,
        workspace: &str,
        cube: &str,
        user: &str,
        environment: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let config = &value["config"]["oss_config"];
        if !config.is_object() {
            return Err(t("cli.memosSkillOss.requireOssConfig"));
        }
        let setting = |key: &str, env: &str| -> Result<String, String> {
            match config.get(key) {
                Some(value) => value.as_str().filter(|s| !s.is_empty()).map(str::to_owned),
                None => environment.get(env).filter(|s| !s.is_empty()).cloned(),
            }
            .ok_or_else(|| t_with_params("cli.memosSkillOss.keyRequired", &[("key", key)]))
        };
        let required = |name: &str| {
            environment
                .get(name)
                .filter(|s| !s.is_empty())
                .cloned()
                .ok_or_else(|| t_with_params("cli.memosSkillOss.envRequired", &[("name", name)]))
        };
        let endpoint = setting("endpoint", "OSS_ENDPOINT")?;
        let region = setting("region", "OSS_REGION")?;
        let bucket = required("OSS_BUCKET_NAME")?;
        let credentials = Credentials {
            access_key_id: required("OSS_ACCESS_KEY_ID")?,
            access_key_secret: required("OSS_ACCESS_KEY_SECRET")?,
            security_token: environment
                .get("OSS_SESSION_TOKEN")
                .filter(|s| !s.is_empty())
                .cloned(),
        };
        let parsed = reqwest::Url::parse(&if endpoint.contains("://") {
            endpoint.clone()
        } else {
            format!("https://{endpoint}")
        })
        .map_err(|_| t("cli.memosSkillOss.invalidEndpoint"))?;
        let path_style = match config.get("use_path_style") {
            Some(value) => value
                .as_bool()
                .ok_or_else(|| t("cli.memosSkillOss.pathStyleNotBoolean"))?,
            None => parsed.host_str().is_some_and(|host| {
                host.parse::<std::net::IpAddr>().is_ok() || host == "localhost"
            }),
        };
        let directory = value["config"]["skills_dir_config"]["skills_oss_dir"]
            .as_str()
            .ok_or_else(|| t("cli.memosSkillOss.skillsDirRequired"))?
            .trim_matches('/')
            .to_owned();
        if directory.is_empty() {
            return Err(t("cli.memosSkillOss.skillsDirNotEmpty"));
        }
        for part in directory.split('/') {
            poem_memory::memos_skill_archive::safe_component(part)?;
        }
        let prefix = format!(
            "{directory}/{}/{}/{}",
            crate::memos_skill_files::scope_component(workspace)?,
            crate::memos_skill_files::scope_component(cube)?,
            crate::memos_skill_files::scope_component(user)?
        );
        let client = OssClient::new(
            &endpoint,
            &bucket,
            &region,
            credentials,
            crate::runtime::model_api_network_guard(context),
            context.timeout,
            path_style,
        )?;
        Ok(Self {
            client,
            prefix,
            user: user.into(),
        })
    }
    pub fn upload(&self, skill: &Value, info: &Value) -> Result<String, String> {
        self.upload_with_intent(skill, info, |_| Ok(()))
            .map(|p| p.url)
    }
    pub(crate) fn upload_with_intent(
        &self,
        skill: &Value,
        info: &Value,
        before_upload: impl FnOnce(&OssPublication) -> Result<(), String>,
    ) -> Result<OssPublication, String> {
        if info["user_id"].as_str() != Some(self.user.as_str()) {
            return Err(t("cli.memosSkillOss.userMismatch"));
        }
        let (name, files) = poem_memory::memos_skill_archive::render_files(skill)?;
        let bytes = poem_memory::memos_skill_archive::encode_zip(&name, &files)?;
        // Extraction precedes commit. Immutable object keys protect old memory
        // URLs even when the later graph/SQLite transaction fails.
        let filename = format!("{name}.{}.zip", uuid::Uuid::new_v4().simple());
        let object_key = format!("{}/{filename}", self.prefix);
        let publication = OssPublication {
            url: self.client.object_url(&object_key)?.to_string(),
            object_key,
            filename,
        };
        before_upload(&publication)?;
        let actual = self.client.put_zip(&publication.object_key, &bytes)?;
        if actual != publication.url {
            return Err(t("cli.memosSkillOss.uploadUrlMismatch"));
        }
        Ok(publication)
    }
    fn recovery_url(&self, locator: &Value) -> Result<String, String> {
        let url = locator["url"]
            .as_str()
            .ok_or_else(|| t("cli.memosSkillOss.recoveryUrlMissing"))?;
        let key = self.key_from_url(url)?;
        let filename = key
            .rsplit('/')
            .next()
            .ok_or_else(|| t("cli.memosSkillOss.recoveryFilenameMissing"))?;
        if locator["publish_protocol"] != "oss-intent-v1"
            || locator["object_key"].as_str() != Some(key.as_str())
            || locator["filename"].as_str() != Some(filename)
            || self.client.object_url(&key)?.as_str() != url
        {
            return Err(t("cli.memosSkillOss.recoveryDescriptorMismatch"));
        }
        Ok(url.to_owned())
    }
    /// Retain cleaned tombstones for periodic deletion. A timed-out PUT can
    /// complete remotely after a successful DELETE; its URL stays fenced.
    pub async fn recover_publications(
        self: &std::sync::Arc<Self>,
        store: &poem_db::sqlite_async::SqliteMemoryStore,
        access: &poem_db::MemoryAccessContext,
        cube: &str,
        cutoff: i64,
    ) -> Result<usize, String> {
        let candidates = store
            .stale_skill_publications_for_backend(access, cube, cutoff, "OSS")
            .await
            .map_err(|e| e.to_string())?;
        let mut completed = 0;
        for (publication, mut locator) in candidates {
            if locator["publish_protocol"].is_null() {
                let previous = locator.clone();
                locator["publish_protocol"] = "oss-intent-v1".into();
                if !crate::memos_skill_files::immutable_legacy_filename(&locator)
                    || self.recovery_url(&locator).is_err()
                {
                    store
                        .defer_skill_publication_recovery(access, cube, &publication)
                        .await
                        .map_err(|e| e.to_string())?;
                    continue;
                }
                if !store
                    .upgrade_legacy_skill_publication(access, cube, &publication, "OSS", &previous)
                    .await
                    .map_err(|e| e.to_string())?
                {
                    continue;
                }
            }
            let url = match self.recovery_url(&locator) {
                Ok(url) => url,
                Err(error) => {
                    tracing::warn!(%error,%publication,"{}", t("cli.log.ossRecoverySkippedDescriptor"));
                    store
                        .defer_skill_publication_recovery(access, cube, &publication)
                        .await
                        .map_err(|e| e.to_string())?;
                    continue;
                }
            };
            if !store
                .claim_stale_skill_publication_cleanup(access, cube, &publication, cutoff)
                .await
                .map_err(|e| e.to_string())?
            {
                store
                    .defer_skill_publication_recovery(access, cube, &publication)
                    .await
                    .map_err(|e| e.to_string())?;
                continue;
            }
            let repository = self.clone();
            match tokio::task::spawn_blocking(move || repository.delete_url(&url)).await {
                Ok(Ok(())) => {
                    if store
                        .finish_skill_publication(access, cube, &publication, false)
                        .await
                        .map_err(|e| e.to_string())?
                    {
                        completed += 1;
                    }
                }
                result => {
                    tracing::warn!(?result,%publication,"{}", t("cli.log.ossRecoveryDeletionDeferred"));
                    store
                        .defer_skill_publication_recovery(access, cube, &publication)
                        .await
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(completed)
    }
    /// An update may remove only an object previously published by this exact
    /// service endpoint/bucket and workspace/Cube/user namespace.
    pub fn delete_url(&self, url: &str) -> Result<(), String> {
        let key = self.key_from_url(url)?;
        self.client.delete_object(&key)
    }
    pub fn plan_replacement(
        &self,
        old: &str,
        new: &str,
        old_memory_id: &str,
    ) -> Result<Option<Value>, String> {
        let old_key = self.key_from_url(old)?;
        let new_key = self.key_from_url(new)?;
        if old_key == new_key {
            return Ok(None);
        }
        if old_memory_id.is_empty() {
            return Err(t("cli.memosSkillOss.cleanupNeedsMemoryId"));
        }
        Ok(Some(
            serde_json::json!({"backend":"OSS","state":"pending_commit_and_reference_check","automatic_cleanup":false,"old_memory_id":old_memory_id,"old_object_url":self.client.object_url(&old_key)?.as_str(),"new_object_url":self.client.object_url(&new_key)?.as_str()}),
        ))
    }
    pub fn delete_if_replaced(&self, old: &str, new: &str) -> Result<(), String> {
        let old = self.key_from_url(old)?;
        let new = self.key_from_url(new)?;
        if old == new {
            return Ok(());
        }
        self.client.delete_object(&old)
    }
    fn key_from_url(&self, url: &str) -> Result<String, String> {
        let incoming =
            reqwest::Url::parse(url).map_err(|_| t("cli.memosSkillOss.invalidOldUrl"))?;
        let marker = self
            .client
            .object_url(&format!("{}/namespace-check.zip", self.prefix))?;
        if incoming.scheme() != marker.scheme()
            || incoming.host_str() != marker.host_str()
            || incoming.port_or_known_default() != marker.port_or_known_default()
            || !incoming.username().is_empty()
            || incoming.password().is_some()
            // Object URLs are immutable locators.  A query string may carry
            // a signature or alternate operation and must never be silently
            // discarded when deriving a deletion key.
            || incoming.query().is_some()
            || incoming.fragment().is_some()
        {
            return Err(t("cli.memosSkillOss.oldUrlOutsideEndpoint"));
        }
        let expected = marker.path().strip_suffix("namespace-check.zip").unwrap();
        let encoded = incoming
            .path()
            .strip_prefix(expected)
            .filter(|s| !s.is_empty() && !s.contains('/'))
            .ok_or_else(|| t("cli.memosSkillOss.oldUrlOutsideNamespace"))?;
        let filename = decode_filename(encoded)?;
        poem_memory::memos_skill_archive::safe_component(&filename)?;
        if !filename.ends_with(".zip") {
            return Err(t("cli.memosSkillOss.oldObjectNotZip"));
        }
        Ok(format!("{}/{filename}", self.prefix))
    }
}
fn decode_filename(value: &str) -> Result<String, String> {
    let mut result = Vec::new();
    let input = value.as_bytes();
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%' {
            if i + 2 >= input.len() {
                return Err(t("cli.memosSkillOss.filenameEncodingInvalid"));
            }
            let text = std::str::from_utf8(&input[i + 1..i + 3])
                .map_err(|_| t("cli.memosSkillOss.filenameEncodingInvalid"))?;
            result.push(
                u8::from_str_radix(text, 16)
                    .map_err(|_| t("cli.memosSkillOss.filenameEncodingInvalid"))?,
            );
            i += 3;
        } else {
            result.push(input[i]);
            i += 1;
        }
    }
    String::from_utf8(result).map_err(|_| t("cli.memosSkillOss.filenameNotUtf8"))
}
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{Read, Write};
    #[test]
    fn rejected_intent_prevents_put_and_recovery_descriptor_cannot_change_namespace() {
        let reader_binding = binding("http://127.0.0.1:1");
        let repository = OssRepository::from_binding_with_environment(
            &reader_binding,
            "w",
            "c",
            "u",
            &environment(),
        )
        .unwrap();
        let error = repository
            .upload_with_intent(
                &json!({"name":"test","description":"test"}),
                &json!({"user_id":"u"}),
                |publication| {
                    let locator = publication.locator();
                    assert_eq!(repository.recovery_url(&locator).unwrap(), publication.url);
                    assert!(!locator.to_string().contains("test-secret"));
                    let mut forged = locator.clone();
                    forged["url"] = json!(publication.url.replace("/63/", "/outside/"));
                    assert!(repository.recovery_url(&forged).is_err());
                    forged = locator.clone();
                    forged["object_key"] = json!("other/key.zip");
                    assert!(repository.recovery_url(&forged).is_err());
                    let changed_endpoint = OssRepository::from_binding_with_environment(
                        &binding("http://127.0.0.1:2"),
                        "w",
                        "c",
                        "u",
                        &environment(),
                    )
                    .unwrap();
                    assert!(changed_endpoint.recovery_url(&locator).is_err());
                    let mut changed_bucket = environment();
                    changed_bucket.insert("OSS_BUCKET_NAME".into(), "different-bucket".into());
                    let changed_bucket = OssRepository::from_binding_with_environment(
                        &binding("http://127.0.0.1:1"),
                        "w",
                        "c",
                        "u",
                        &changed_bucket,
                    )
                    .unwrap();
                    assert!(changed_bucket.recovery_url(&locator).is_err());
                    let mut rotated = environment();
                    rotated.insert("OSS_ACCESS_KEY_SECRET".into(), "rotated-secret".into());
                    let rotated = OssRepository::from_binding_with_environment(
                        &binding("http://127.0.0.1:1"),
                        "w",
                        "c",
                        "u",
                        &rotated,
                    )
                    .unwrap();
                    assert_eq!(rotated.recovery_url(&locator).unwrap(), publication.url);
                    Err("intent storage failed".into())
                },
            )
            .unwrap_err();
        assert_eq!(error, "intent storage failed");
    }
    pub(crate) fn binding(endpoint: &str) -> ReaderBinding {
        let mut context =
            crate::CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        context.runtime_config.project.sandbox = None;
        context.timeout = std::time::Duration::from_secs(3);
        context.runtime_config.project.legacy_extra.insert("memoryReader".into(),json!({"backend":"multimodal_struct","config":{"llm":{"backend":"openai","config":{"api_key":"unused","api_base":"http://127.0.0.1:9","model_name_or_path":"unused"}},"embedder":{"backend":"universal_api","config":{"provider":"openai","api_key":"unused","base_url":"http://127.0.0.1:9","model_name_or_path":"unused"}},"chunker":{"backend":"sentence","config":{}},"oss_config":{"region":"cn-hangzhou","endpoint":endpoint,"use_path_style":true},"skills_dir_config":{"skills_oss_dir":"skills"}}}));
        crate::memos_reader_factory::bind_fast_multimodal(&context).unwrap()
    }
    pub(crate) fn environment() -> BTreeMap<String, String> {
        BTreeMap::from([
            ("OSS_BUCKET_NAME".into(), "test-bucket".into()),
            ("OSS_ACCESS_KEY_ID".into(), "test-id".into()),
            ("OSS_ACCESS_KEY_SECRET".into(), "test-secret".into()),
            ("OSS_SESSION_TOKEN".into(), "test-session".into()),
        ])
    }
    pub(crate) fn server(
        statuses: Vec<u16>,
    ) -> (String, std::thread::JoinHandle<Vec<(String, Vec<u8>)>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let thread = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for status in statuses {
                let (mut socket, _) = listener.accept().unwrap();
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                let end = loop {
                    if let Some(i) = bytes.windows(4).position(|s| s == b"\r\n\r\n") {
                        break i + 4;
                    }
                    let count = socket.read(&mut buffer).unwrap();
                    assert_ne!(count, 0);
                    bytes.extend_from_slice(&buffer[..count]);
                };
                let header = String::from_utf8(bytes[..end].to_vec()).unwrap();
                let length = header
                    .lines()
                    .find_map(|line| {
                        line.to_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|s| s.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                while bytes.len() < end + length {
                    let count = socket.read(&mut buffer).unwrap();
                    assert_ne!(count, 0);
                    bytes.extend_from_slice(&buffer[..count]);
                }
                requests.push((header, bytes[end..end + length].to_vec()));
                write!(
                    socket,
                    "HTTP/1.1 {status} Test\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
            }
            requests
        });
        (endpoint, thread)
    }
    #[test]
    fn actual_scoped_skill_archive_upload_and_delete_use_signed_requests() {
        let (endpoint, server) = server(vec![200, 200]);
        let binding = binding(&endpoint);
        let repository =
            OssRepository::from_binding_with_environment(&binding, "w", "c", "u", &environment())
                .unwrap();
        let url=repository.upload(&json!({"name":"Tea Skill","description":"actual skill","scripts":{"run":"print('tea')"}}),&json!({"user_id":"u"})).unwrap();
        assert!(
            url.starts_with(&format!(
                "{endpoint}/test-bucket/skills/77/63/75/tea_skill."
            )) && url.ends_with(".zip")
        );
        let filename = url.rsplit('/').next().unwrap();
        assert!(
            repository
                .delete_url(&url.replace("/63/", "/626164/"))
                .is_err()
        );
        assert!(
            repository
                .delete_url(&url.replace(filename, "%2Foutside.zip"))
                .is_err()
        );
        assert!(
            repository
                .upload(&json!({"name":"bad"}), &json!({"user_id":"other"}))
                .is_err()
        );
        repository
            .delete_if_replaced(&url.replace("tea_skill.", "tea%5Fskill."), &url)
            .unwrap();
        let new_url = repository
            .upload(
                &json!({"name":"Tea Skill","description":"new skill"}),
                &json!({"user_id":"u"}),
            )
            .unwrap();
        assert_ne!(url, new_url);
        let cleanup = repository
            .plan_replacement(&url, &new_url, "authorized-old-id")
            .unwrap()
            .unwrap();
        assert_eq!(cleanup["automatic_cleanup"], false);
        assert_eq!(cleanup["state"], "pending_commit_and_reference_check");
        assert_eq!(cleanup["old_object_url"], url);
        // Signed query parameters are not part of the immutable object URL;
        // accepting them here could delete a key different from the one the
        // caller authorized.
        assert!(
            repository
                .delete_url(&format!("{url}?old_signature=ignored"))
                .is_err()
        );
        let requests = server.join().unwrap();
        // Only the two uploads reach the fixture: the replacement call below
        // normalizes to the same object key and therefore correctly skips DELETE.
        assert_eq!(requests.len(), 2);
        let parsed =
            poem_memory::memos_skill_archive::parse_zip(&requests[0].1, "fallback").unwrap();
        assert_eq!(parsed["description"], "actual skill");
        assert_eq!(parsed["scripts"]["run.py"], "print('tea')");
        for (header, _) in requests {
            assert!(
                header
                    .to_lowercase()
                    .contains("authorization: oss4-hmac-sha256 credential=test-id/")
            );
            assert!(
                header
                    .to_lowercase()
                    .contains("x-oss-security-token: test-session")
            );
            assert!(!header.contains("test-secret"));
        }
    }
    #[test]
    fn missing_credentials_and_remote_errors_do_not_return_upload_success() {
        let absent_binding = binding("http://127.0.0.1:1");
        assert!(
            OssRepository::from_binding_with_environment(
                &absent_binding,
                "w",
                "c",
                "u",
                &BTreeMap::new()
            )
            .is_err()
        );
        let (endpoint, server) = server(vec![403]);
        let binding = binding(&endpoint);
        let repository =
            OssRepository::from_binding_with_environment(&binding, "w", "c", "u", &environment())
                .unwrap();
        let error = repository
            .upload(
                &json!({"name":"skill","description":"actual"}),
                &json!({"user_id":"u"}),
            )
            .unwrap_err();
        assert_eq!(error, "OSS PUT failed with HTTP 403");
        assert_eq!(server.join().unwrap().len(), 1);
    }
}

//! Upstream Cube repository transport (git clone), isolated from runtime config.
use crate::CliContext;
use poem_i18n::t;
use std::{
    process::{Command, Stdio},
    time::Instant,
};

fn stop_clone(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .creation_flags(0x08000000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{}", child.id())])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub(crate) fn cleanup_staging(directory: tempfile::TempDir) -> Result<(), String> {
    let path = directory.path().to_path_buf();
    if directory.close().is_ok() {
        return Ok(());
    }
    // Windows may release descendant process directory handles shortly after
    // taskkill/WaitForSingleObject. Do not silently discard TempDir drop errors.
    let deadline = Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match std::fs::remove_dir_all(&path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) if Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
            Err(_) => return Err(t("cli.memosCubeRepository.stagingCleanupIncomplete")),
        }
    }
}

pub(crate) fn repository_url(repo: &str, base: &str) -> Result<url::Url, String> {
    if repo.is_empty()
        || repo.split('/').any(|part| {
            part.is_empty()
                || matches!(part, "." | "..")
                || !part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        })
    {
        return Err(t("cli.memosCubeRepository.invalidName"));
    }
    let mut url = url::Url::parse(base).map_err(|_| t("cli.memosCubeRepository.invalidBaseUrl"))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(t("cli.memosCubeRepository.requiresHttpBase"));
    }
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|_| t("cli.memosCubeRepository.invalidBasePath"))?;
        path.pop_if_empty();
        for segment in repo.split('/') {
            path.push(segment);
        }
    }
    Ok(url)
}

pub(crate) fn download(
    context: &CliContext,
    repo: &str,
    base: &str,
) -> Result<tempfile::TempDir, String> {
    if !context.allow_write {
        return Err(t("cli.memosCubeRepository.downloadNeedsWrite"));
    }
    let url = repository_url(repo, base)?;
    let guard = crate::runtime::model_api_network_guard(context);
    guard
        .check_url(url.as_str())
        .map_err(|error| error.to_string())?;
    let directory = tempfile::Builder::new()
        .prefix(".memos-cube-repo-")
        .tempdir_in(&context.workspace_root)
        .map_err(|_| t("cli.memosCubeRepository.createStagingFailed"))?;
    let target = directory.path().join("repository");
    let template = directory.path().join("empty-template");
    std::fs::create_dir(&template)
        .map_err(|_| t("cli.memosCubeRepository.createTemplateFailed"))?;
    let mut command = Command::new("git");
    command
        .args([
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.http.allow=always",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "http.followRedirects=false",
            "-c",
            "credential.helper=",
            "-c",
            "submodule.recurse=false",
        ])
        .arg("-c")
        .arg(format!("core.hooksPath={}", template.display()))
        .arg("-c")
        .arg(format!(
            "http.proxy={}",
            guard.proxy_for(url.as_str()).unwrap_or_default()
        ))
        .arg("-c")
        .arg(format!("init.templateDir={}", template.display()))
        // Shallow clones require smart HTTP. Git's dumb HTTP transport can
        // follow server-controlled http-alternates outside the checked origin.
        .args([
            "clone",
            "--depth",
            "1",
            "--no-recurse-submodules",
            "--",
            url.as_str(),
        ])
        .arg(&target)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_COUNT", "0")
        .env("GIT_ALLOW_PROTOCOL", "http:https")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_TEMPLATE_DIR")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env_remove("GIT_EXEC_PATH")
        .env_remove("GIT_PROXY_COMMAND")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .current_dir(directory.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command
        .spawn()
        .map_err(|_| t("cli.memosCubeRepository.startGitFailed"))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(directory),
            Ok(Some(_)) => {
                cleanup_staging(directory)?;
                return Err(t("cli.memosCubeRepository.cloneFailed"));
            }
            Ok(None) if start.elapsed() < context.timeout => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
            result => {
                stop_clone(&mut child);
                cleanup_staging(directory)?;
                return Err(if result.is_err() {
                    t("cli.memosCubeRepository.monitorFailed")
                } else {
                    t("cli.memosCubeRepository.cloneTimedOut")
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dumb_http_is_rejected_before_fetching_objects_or_alternate_origins() {
        use std::io::{Read, Write};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let root = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let finished = stop.clone();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + std::time::Duration::from_secs(6);
            let mut requests = 0;
            while !finished.load(Ordering::SeqCst) && Instant::now() < deadline {
                let (mut socket, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("{error}"),
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                    .unwrap();
                let mut bytes = Vec::new();
                while !bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                    let mut buffer = [0; 4096];
                    let count = socket.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&buffer[..count]);
                }
                let request = String::from_utf8_lossy(&bytes);
                let route = request
                    .lines()
                    .next()
                    .unwrap()
                    .split_whitespace()
                    .nth(1)
                    .unwrap();
                assert!(
                    route.contains("/info/refs") || route.ends_with("/HEAD"),
                    "unexpected object/alternate request: {route}"
                );
                let body = if route.ends_with("/HEAD") {
                    "ref: refs/heads/main\n"
                } else {
                    "1111111111111111111111111111111111111111\trefs/heads/main\n"
                };
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                requests += 1;
            }
            requests
        });
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(root.path().to_path_buf());
        context.allow_write = true;
        context.timeout = std::time::Duration::from_secs(4);
        context.runtime_config.project.sandbox = None;
        let result = download(
            &context,
            "owner/cube",
            &format!("http://{address}/datasets"),
        );
        stop.store(true, Ordering::SeqCst);
        assert!(server.join().unwrap() > 0);
        assert_eq!(result.err().unwrap(), "Cube repository clone failed");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }
    #[test]
    fn stalled_git_clone_times_out_and_removes_staging() {
        let root = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + std::time::Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok((socket, _)) = listener.accept() {
                    std::thread::sleep(std::time::Duration::from_secs(3));
                    drop(socket);
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        });
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(root.path().to_path_buf());
        context.allow_write = true;
        context.timeout = std::time::Duration::from_secs(2);
        context.runtime_config.project.sandbox = None;
        let result = download(
            &context,
            "owner/cube",
            &format!("http://{address}/datasets"),
        );
        assert_eq!(result.err().unwrap(), "Cube repository clone timed out");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
        server.join().unwrap();
    }
    #[test]
    fn permissions_and_network_policy_reject_before_creating_staging() {
        let root = tempfile::tempdir().unwrap();
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(root.path().to_path_buf());
        context.allow_write = false;
        assert!(
            download(&context, "owner/cube", "https://blocked.example")
                .err()
                .unwrap()
                .contains("write permission")
        );
        context.allow_write = true;
        context.runtime_config.project.sandbox = Some(
            serde_json::json!({"enabled":true,"network":{"allowedDomains":["allowed.example"]}}),
        );
        assert!(download(&context, "owner/cube", "https://blocked.example").is_err());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }
    #[test]
    fn repository_urls_preserve_base_paths_and_reject_option_and_path_injection() {
        assert_eq!(
            repository_url("owner/cube", "https://huggingface.co/datasets/")
                .unwrap()
                .as_str(),
            "https://huggingface.co/datasets/owner/cube"
        );
        for repo in [
            "",
            "../cube",
            "owner//cube",
            "owner/..",
            "--upload-pack=x",
            "owner/cube?x",
            "owner/%2e%2e",
            "owner\\cube",
        ] {
            assert!(
                repository_url(repo, "https://example.com").is_err(),
                "{repo}"
            );
        }
        for base in [
            "file:///tmp",
            "ssh://host/path",
            "https://user:secret@host",
            "https://host?x",
            "https://host#x",
        ] {
            assert!(repository_url("cube", base).is_err());
        }
    }
    #[test]
    fn real_git_downloads_smart_http_repository_and_cleans_staging() {
        use std::io::{Read, Write};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        std::fs::create_dir(&source).unwrap();
        let graph_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let graph_address = graph_listener.local_addr().unwrap();
        let id = "11111111-1111-4111-8111-111111111111";
        let graph_server = std::thread::spawn(move || {
            for index in 0..2 {
                let (mut socket, _) = graph_listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                let request: serde_json::Value = loop {
                    let mut buffer = [0; 4096];
                    let count = socket.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&buffer[..count]);
                    if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                        let length = String::from_utf8_lossy(&bytes[..end])
                            .lines()
                            .find_map(|line| {
                                let (key, value) = line.split_once(':')?;
                                key.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().unwrap())
                            })
                            .unwrap();
                        if bytes.len() >= end + 4 + length {
                            break serde_json::from_slice(&bytes[end + 4..end + 4 + length])
                                .unwrap();
                        }
                    }
                };
                assert!(request["parameters"].to_string().contains("alice"));
                assert!(request["parameters"].to_string().contains("cube"));
                let response = if index == 0 {
                    assert_eq!(request["parameters"]["nodes"][0]["memory"], "downloaded memory");
                    serde_json::json!({"data":{"fields":["changed"],"values":[[1]]}})
                } else {
                    serde_json::json!({"data":{"fields":["node"],"values":[[{"id":id,"memory":"downloaded memory","user_name":"tenant","user_id":"alice","mem_cube_id":"cube","memory_type":"LongTermMemory","status":"activated"}]]}})
                }.to_string();
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).unwrap();
            }
        });
        let model =
            serde_json::json!({"backend":"ollama","config":{"model_name_or_path":"fixture"}});
        let target_config = poem_config::memos_cube_config::GeneralMemCubeConfig::parse(&serde_json::json!({"user_id":"alice","cube_id":"cube","text_mem":{"backend":"tree_text","config":{
            "extractor_llm":model,"dispatcher_llm":model,
            "embedder":{"backend":"ollama","config":{"model_name_or_path":"embedding","embedding_dims":2}},
            "graph_db":{"backend":"neo4j","config":{"uri":format!("http://{graph_address}"),"user":"fixture","password":"fixture","db_name":"neo4j","user_name":"tenant","use_multi_db":false,"auto_create":false,"embedding_dimension":2}}
        }}}), &Default::default()).unwrap().to_value();
        let mut repo_config = target_config.clone();
        repo_config["text_mem"]["config"]["graph_db"]["config"]["uri"] =
            serde_json::json!("http://127.0.0.1:1");
        let config_text = serde_json::to_string(&repo_config).unwrap();
        let git = |directory: &std::path::Path, args: &[&str]| {
            assert!(
                Command::new("git")
                    .current_dir(directory)
                    .args(args)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .env(
                        "GIT_CONFIG_GLOBAL",
                        if cfg!(windows) { "NUL" } else { "/dev/null" }
                    )
                    .status()
                    .expect("Git is required for this local repository fixture")
                    .success()
            );
        };
        git(&source, &["init", "--initial-branch=main"]);
        std::fs::write(source.join("config.json"), &config_text).unwrap();
        let mut item = poem_memory::memos::TextualMemoryItem::new("downloaded memory");
        item.id = id.into();
        item.metadata["user_id"] = serde_json::json!("alice");
        item.metadata["mem_cube_id"] = serde_json::json!("cube");
        std::fs::write(
            source.join("textual_memory.json"),
            serde_json::to_vec(&serde_json::json!({"nodes":[item],"edges":[]})).unwrap(),
        )
        .unwrap();
        git(&source, &["add", "."]);
        git(
            &source,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "snapshot",
            ],
        );
        let bare = root.path().join("cube.git");
        assert!(
            Command::new("git")
                .args(["clone", "--bare"])
                .arg(&source)
                .arg(&bare)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
        );
        git(&bare, &["update-server-info"]);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let finished = stop.clone();
        let project_root = root.path().to_path_buf();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + std::time::Duration::from_secs(60);
            while !finished.load(Ordering::SeqCst) && Instant::now() < deadline {
                let (mut socket, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("{error}"),
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                    .unwrap();
                let mut request = Vec::new();
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    let mut buffer = [0; 4096];
                    let count = socket.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    request.extend_from_slice(&buffer[..count]);
                }
                let end = request
                    .windows(4)
                    .position(|window| window == b"\r\n\r\n")
                    .unwrap();
                let header = String::from_utf8_lossy(&request[..end]).into_owned();
                let mut line = header.lines().next().unwrap().split_whitespace();
                let method = line.next().unwrap();
                let target = line.next().unwrap();
                let (route, query) = target.split_once('?').unwrap_or((target, ""));
                let relative = route.strip_prefix("/datasets/owner/cube/").unwrap();
                assert!(
                    matches!(relative, "info/refs" | "git-upload-pack"),
                    "{route}"
                );
                let content_length = header
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                while request.len() < end + 4 + content_length {
                    let mut buffer = [0; 4096];
                    let count = socket.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    request.extend_from_slice(&buffer[..count]);
                }
                let mut backend = Command::new("git")
                    .arg("http-backend")
                    .env("GIT_PROJECT_ROOT", &project_root)
                    .env("GIT_HTTP_EXPORT_ALL", "1")
                    .env("PATH_INFO", format!("/cube.git/{relative}"))
                    .env("REQUEST_METHOD", method)
                    .env("QUERY_STRING", query)
                    .env("CONTENT_TYPE", "application/x-git-upload-pack-request")
                    .env("CONTENT_LENGTH", content_length.to_string())
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap();
                backend
                    .stdin
                    .take()
                    .unwrap()
                    .write_all(&request[end + 4..end + 4 + content_length])
                    .unwrap();
                let output = backend.wait_with_output().unwrap();
                assert!(output.status.success());
                let split = output
                    .stdout
                    .windows(4)
                    .position(|window| window == b"\r\n\r\n")
                    .unwrap();
                let cgi_header = String::from_utf8_lossy(&output.stdout[..split]);
                let content_type = cgi_header
                    .lines()
                    .find_map(|line| line.strip_prefix("Content-Type: "))
                    .unwrap();
                assert!(!cgi_header.contains("Status:"), "{cgi_header}");
                let body = &output.stdout[split + 4..];
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                socket.write_all(body).unwrap();
            }
        });
        let mut context = CliContext::from_runtime_config(poem_config::ResolvedConfig::default())
            .with_workspace_root(root.path().to_path_buf());
        context.allow_write = true;
        context.timeout = std::time::Duration::from_secs(15);
        context.runtime_config.project.sandbox = None;
        let result = download(
            &context,
            "owner/cube",
            &format!("http://{address}/datasets"),
        );
        let directory = result.unwrap();
        let staging = directory.path().to_path_buf();
        assert_eq!(
            std::fs::read_to_string(staging.join("repository/config.json")).unwrap(),
            config_text
        );
        drop(directory);
        assert!(!staging.exists());
        context.config.insert("userId".into(), "alice".into());
        context.runtime_config.project.legacy_extra.insert(
            "memoryCubes".into(),
            serde_json::json!({"cube":target_config}),
        );
        let facade = crate::memos_service_runtime::MosFacade::new(
            context,
            poem_protocol::SessionId::new("repository-import").unwrap(),
        );
        let imported = facade.cube_load_from_repo(
            "cube",
            "owner/cube",
            Some(&format!("http://{address}/datasets")),
            None,
        );
        imported.unwrap();
        assert_eq!(
            facade
                .cube_get("cube", poem_memory::memos_cube::MemoryType::Text, id)
                .unwrap()
                .unwrap()
                .memory,
            "downloaded memory"
        );
        graph_server.join().unwrap();
        let access = crate::memory::memory_access_context(facade.context(), facade.session_id());
        let path = crate::memory::persistent_memory_database_path(facade.context());
        let setup_access = access.clone();
        let setup_path = path.clone();
        crate::memory::run_memory_async(
            async move {
                if let Some(parent) = setup_path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let store = poem_db::sqlite_async::SqliteMemoryStore::new(setup_path).await?;
                store.ensure_memos_identity(&setup_access).await
            },
            facade.context().timeout,
        )
        .unwrap();
        let base = format!("http://{address}/datasets");
        // Repository configs cannot install arbitrary remote graph runtimes.
        assert!(
            facade
                .cube_install_from_repo("owner/cube", Some(&base))
                .is_err()
        );
        assert!(facade.cube_registrations().unwrap().is_empty());
        let local_config = poem_config::memos_cube_config::GeneralMemCubeConfig::parse(&serde_json::json!({
            "user_id":"alice","cube_id":"downloaded-local","text_mem":{"backend":"naive_text","config":{"extractor_llm":model}}
        }), &Default::default()).unwrap().to_value();
        std::fs::write(
            source.join("config.json"),
            serde_json::to_vec(&local_config).unwrap(),
        )
        .unwrap();
        let mut local_item = poem_memory::memos::TextualMemoryItem::new("installed from real Git");
        local_item.id = id.into();
        local_item.metadata["user_id"] = serde_json::json!("alice");
        local_item.metadata["mem_cube_id"] = serde_json::json!("downloaded-local");
        std::fs::write(
            source.join("textual_memory.json"),
            serde_json::to_vec(&vec![local_item]).unwrap(),
        )
        .unwrap();
        git(&source, &["add", "."]);
        git(
            &source,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "local installation",
            ],
        );
        git(&source, &["push", bare.to_str().unwrap(), "main"]);
        assert_eq!(
            facade
                .cube_install_from_repo_as("owner/cube", Some(&base), None)
                .unwrap(),
            "owner/cube"
        );
        assert_eq!(
            facade
                .cube_install_from_repo("owner/cube", Some(&base))
                .unwrap(),
            "downloaded-local"
        );
        stop.store(true, Ordering::SeqCst);
        server.join().unwrap();
        let reopened = crate::memos_service_runtime::MosFacade::new(
            facade.context().clone(),
            facade.session_id().clone(),
        );
        assert_eq!(
            reopened
                .cube_get("owner/cube", poem_memory::memos_cube::MemoryType::Text, id)
                .unwrap()
                .unwrap()
                .memory,
            "installed from real Git"
        );
        assert_eq!(
            reopened
                .cube_get(
                    "downloaded-local",
                    poem_memory::memos_cube::MemoryType::Text,
                    id
                )
                .unwrap()
                .unwrap()
                .memory,
            "installed from real Git"
        );
        assert_eq!(reopened.cube_registrations().unwrap().len(), 1);
        let record = crate::memory::run_memory_async(
            async move {
                poem_db::sqlite_async::SqliteMemoryStore::new(path)
                    .await?
                    .memos_cube(&access, "downloaded-local")
                    .await
            },
            facade.context().timeout,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            record.cube_path.as_deref(),
            Some(format!("{base}/owner/cube").as_str())
        );
        assert!(!std::fs::read_dir(root.path()).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".memos-cube-repo-")
        }));
    }
}

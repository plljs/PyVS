//! Explicit HTTP lifecycle bridge to operator-registered native Cube runtimes.
use crate::memory_api::{MemoryApi, MemoryApiError, MemoryIdentity};
use poem_cli::memos_service_runtime::MosFacade;
use poem_memory::{memos::TextualMemoryItem, memos_cube::MemoryType};
use serde::Deserialize;
use serde_json::{Map, Value, json};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    identity: MemoryIdentity,
    operation: String,
    #[serde(default)]
    memory_type: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    ids: Vec<String>,
    #[serde(default)]
    item: Option<TextualMemoryItem>,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    top_k: Option<usize>,
    #[serde(default)]
    items: Vec<TextualMemoryItem>,
    #[serde(default)]
    conversations: Vec<Vec<Value>>,
    #[serde(default)]
    info: Map<String, Value>,
    #[serde(default)]
    msg_type: Option<String>,
    #[serde(default)]
    max_workers: Option<usize>,
}
fn invalid(reason: impl Into<String>) -> MemoryApiError {
    MemoryApiError::Validation(reason.into())
}
fn map_error(error: poem_cli::CliError) -> MemoryApiError {
    match error {
        poem_cli::CliError::PermissionDenied => {
            MemoryApiError::Forbidden("Cube operation denied".into())
        }
        poem_cli::CliError::InvalidInput { reason } => invalid(reason),
        _ => MemoryApiError::Upstream(error.to_string()),
    }
}
fn run(facade: MosFacade, request: Request, slot: MemoryType) -> Result<Value, MemoryApiError> {
    let cube = &request.identity.cube_id;
    let required_id = || request.id.as_deref().ok_or_else(|| invalid("id required"));
    match request.operation.as_str() {
        "get" => {
            Ok(json!({"memory":facade.cube_get(cube,slot,required_id()?).map_err(map_error)?}))
        }
        "get_all" => Ok(json!({"memories":facade.cube_get_all(cube,slot).map_err(map_error)?})),
        "export" => Ok(
            json!({"cube_id":cube,"memory_type":request.memory_type.as_deref().unwrap_or("text_mem"),"snapshot":facade.cube_export(cube,slot).map_err(map_error)?}),
        ),
        "search" => Ok(
            json!({"memories":facade.cube_search(cube,slot,request.query.as_deref().ok_or_else(||invalid("query required"))?,request.top_k.unwrap_or(10)).map_err(map_error)?}),
        ),
        "initialize" => {
            facade.cube_initialize(cube, slot).map_err(map_error)?;
            Ok(json!({"initialized":true}))
        }
        "add" => Ok(json!({"ids":facade.cube_add(cube,slot,request.items).map_err(map_error)?})),
        "update" => {
            let id = required_id()?.to_owned();
            facade
                .cube_update(
                    cube,
                    slot,
                    &id,
                    request.item.ok_or_else(|| invalid("item required"))?,
                )
                .map_err(map_error)?;
            Ok(json!({"updated":true,"id":id}))
        }
        "delete" => {
            let mut ids = request.ids;
            if let Some(id) = request.id {
                ids.push(id);
            }
            if ids.is_empty() {
                return Err(invalid("delete requires id or ids"));
            }
            facade.cube_delete(cube, slot, &ids).map_err(map_error)?;
            // Remote adapters acknowledge execution; do not invent a deleted count.
            Ok(json!({"acknowledged":true,"ids":ids}))
        }
        "extract" | "get_memory" => Ok(json!(
            facade
                .cube_get_memory(
                    cube,
                    slot,
                    &request.conversations,
                    request.msg_type.as_deref().unwrap_or("conversation"),
                    &request.info,
                    request.max_workers.unwrap_or(8)
                )
                .map_err(map_error)?
        )),
        "ingest" => Ok(json!(
            facade
                .cube_ingest(
                    cube,
                    slot,
                    &request.conversations,
                    request.msg_type.as_deref().unwrap_or("conversation"),
                    &request.info,
                    request.max_workers.unwrap_or(8)
                )
                .map_err(map_error)?
        )),
        _ => Err(invalid("unknown Cube operation")),
    }
}
pub(crate) async fn execute(
    api: &MemoryApi,
    context: Option<poem_cli::CliContext>,
    body: Option<Value>,
) -> Result<Value, MemoryApiError> {
    execute_with(api, context, body, run).await
}
async fn execute_with<F>(
    api: &MemoryApi,
    context: Option<poem_cli::CliContext>,
    body: Option<Value>,
    runner: F,
) -> Result<Value, MemoryApiError>
where
    F: FnOnce(MosFacade, Request, MemoryType) -> Result<Value, MemoryApiError> + Send + 'static,
{
    let mut context = context.ok_or_else(|| {
        MemoryApiError::ServiceUnavailable("Cube runtime is not configured".into())
    })?;
    let body = body.ok_or_else(|| invalid("JSON body required"))?;
    if serde_json::to_vec(&body)
        .map_err(|_| invalid("invalid Cube JSON"))?
        .len()
        > 8 * 1024 * 1024
    {
        return Err(invalid("Cube request exceeds limit"));
    }
    let mut request: Request =
        serde_json::from_value(body).map_err(|error| invalid(error.to_string()))?;
    request.identity.validate()?;
    if request.identity.workspace_id
        != poem_cli::memory::memory_workspace_id(&context.workspace_root)
    {
        return Err(MemoryApiError::Forbidden("Cube workspace mismatch".into()));
    }
    let user = request
        .identity
        .user_id
        .as_ref()
        .ok_or_else(|| MemoryApiError::Forbidden("Cube runtime requires user identity".into()))?
        .clone();
    let session = request
        .identity
        .session_id
        .as_ref()
        .ok_or_else(|| invalid("Cube runtime requires sessionId"))?
        .clone();
    let session_id =
        poem_protocol::SessionId::new(&session).map_err(|error| invalid(error.to_string()))?;
    let slot =
        MemoryType::parse(request.memory_type.as_deref().unwrap_or("text_mem")).map_err(invalid)?;
    let write = match request.operation.as_str() {
        "get" | "get_all" | "export" | "search" | "extract" | "get_memory" => false,
        "add" | "update" | "delete" | "ingest" | "initialize" => true,
        _ => return Err(invalid("unknown Cube operation")),
    };
    if write && !context.allow_write {
        return Err(MemoryApiError::Forbidden("Cube writes disabled".into()));
    }
    if request.top_k.is_some_and(|n| n > 10000)
        || request.ids.len() > 10000
        || request.items.len() > 10000
        || request.max_workers.is_some_and(|n| !(1..=32).contains(&n))
    {
        return Err(invalid("invalid Cube limit/worker count"));
    }
    for id in request.id.iter().chain(request.ids.iter()) {
        poem_memory::memos::validate_item_id(id).map_err(invalid)?;
    }
    if request.operation == "get" && request.id.is_none() {
        return Err(invalid("get requires id"));
    }
    if request.operation == "delete" && request.id.is_none() && request.ids.is_empty() {
        return Err(invalid("delete requires id or ids"));
    }
    if request.operation == "update"
        && (request.id.is_none()
            || request
                .item
                .as_ref()
                .is_none_or(|item| Some(&item.id) != request.id.as_ref()))
    {
        return Err(invalid("update requires matching id and item"));
    }
    for (key, value) in [
        ("user_id", user.as_str()),
        ("mem_cube_id", request.identity.cube_id.as_str()),
        ("session_id", session.as_str()),
    ] {
        if request
            .info
            .get(key)
            .is_some_and(|incoming| !incoming.is_null() && incoming.as_str() != Some(value))
        {
            return Err(MemoryApiError::Forbidden(
                "Cube context identity mismatch".into(),
            ));
        }
        request.info.insert(key.into(), json!(value));
    }
    for item in request.items.iter_mut().chain(request.item.iter_mut()) {
        let metadata = item
            .metadata
            .as_object_mut()
            .ok_or_else(|| invalid("Cube metadata must be object"))?;
        for (key, value) in [
            ("user_id", user.as_str()),
            ("mem_cube_id", request.identity.cube_id.as_str()),
        ] {
            if metadata
                .get(key)
                .is_some_and(|incoming| !incoming.is_null() && incoming.as_str() != Some(value))
            {
                return Err(MemoryApiError::Forbidden(
                    "Cube item identity mismatch".into(),
                ));
            }
            metadata.insert(key.into(), json!(value));
        }
    }
    let identity = request.identity.clone();
    // Keep the store alive across the future; callers cannot supply endpoints.
    if !api
        .sqlite_store()
        .memos_cube_access(&identity.access(), &identity.cube_id)
        .await?
    {
        return Err(MemoryApiError::Forbidden("Cube access denied".into()));
    }
    context.config.insert("userId".into(), user);
    context.agent_worker_name = identity.agent_id.clone();
    let result = tokio::task::spawn_blocking(move || {
        runner(MosFacade::new(context, session_id), request, slot)
    })
    .await?;
    if !api
        .sqlite_store()
        .memos_cube_access(&identity.access(), &identity.cube_id)
        .await?
    {
        return Err(MemoryApiError::Forbidden(
            "Cube access revoked during operation; remote writes may already have committed".into(),
        ));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn setup() -> (
        tempfile::TempDir,
        MemoryApi,
        poem_cli::CliContext,
        MemoryIdentity,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let api = MemoryApi::open(directory.path().join("memory.sqlite"))
            .await
            .unwrap();
        let mut context =
            poem_cli::CliContext::from_runtime_config(poem_config::ResolvedConfig::default());
        context.workspace_root = directory.path().to_owned();
        context.allow_write = true;
        context
            .config
            .insert("currentSessionId".into(), "old-session".into());
        let identity = MemoryIdentity {
            workspace_id: poem_cli::memory::memory_workspace_id(directory.path()),
            cube_id: "cube".into(),
            user_id: Some("root".into()),
            agent_id: None,
            session_id: Some("http-session".into()),
        };
        api.create_cube(crate::CreateCubeRequest {
            identity: identity.clone(),
            name: None,
            path: None,
        })
        .await
        .unwrap();
        (directory, api, context, identity)
    }
    #[tokio::test]
    async fn cube_bridge_binds_session_and_rechecks_authority_after_remote_work() {
        let (_directory, api, context, identity) = setup().await;
        let (started, ready) = tokio::sync::oneshot::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let task_api = api.clone();
        let body = json!({"identity":identity,"operation":"export"});
        let task = tokio::spawn(async move {
            execute_with(
                &task_api,
                Some(context),
                Some(body),
                move |facade, request, _| {
                    assert_eq!(facade.session_id().as_str(), "http-session");
                    assert_eq!(facade.context().config["currentSessionId"], "http-session");
                    assert_eq!(request.info["session_id"], "http-session");
                    started.send(()).unwrap();
                    resume.recv().unwrap();
                    Ok(json!({"snapshot":{"sensitive":"remote response"}}))
                },
            )
            .await
        });
        ready.await.unwrap();
        api.sqlite_store()
            .delete_memos_cube(&identity.access(), &identity.cube_id)
            .await
            .unwrap();
        release.send(()).unwrap();
        assert!(matches!(
            task.await.unwrap(),
            Err(MemoryApiError::Forbidden(_))
        ));
    }
    #[tokio::test]
    async fn http_cube_lifecycle_rejects_readonly_foreign_context_and_untrusted_endpoints() {
        use crate::{HttpMethod, HttpRequest, MemOsHttpAdapter};
        let (_directory, api, mut context, identity) = setup().await;
        context.allow_write = false;
        let adapter = MemOsHttpAdapter::new(api.clone()).with_cube_context(context.clone());
        for operation in ["add", "update", "delete", "initialize", "ingest"] {
            let response = adapter
                .handle(HttpRequest::json(
                    HttpMethod::Post,
                    "/product/cube/execute",
                    json!({"identity":identity,"operation":operation}),
                ))
                .await;
            assert_eq!(response.status, 403, "{operation}: {}", response.body);
        }
        let adapter = MemOsHttpAdapter::new(api.clone()).with_cube_context(context);
        for body in [
            json!({"identity":identity,"operation":"get_all","info":{"session_id":"other"}}),
            json!({"identity":identity,"operation":"get_all","info":{"user_id":"other"}}),
        ] {
            let response = adapter
                .handle(HttpRequest::json(
                    HttpMethod::Post,
                    "/product/cube/execute",
                    body,
                ))
                .await;
            assert_eq!(response.status, 403, "{}", response.body);
        }
        let response=adapter.handle(HttpRequest::json(HttpMethod::Post,"/product/cube/execute",json!({"identity":identity,"operation":"export","config":{"uri":"https://untrusted.invalid"}}))).await;
        assert_eq!(response.status, 422);
        let mut unknown = identity.clone();
        unknown.cube_id = "not-granted".into();
        let response = adapter
            .handle(HttpRequest::json(
                HttpMethod::Post,
                "/product/cube/execute",
                json!({"identity":unknown,"operation":"export"}),
            ))
            .await;
        assert_eq!(response.status, 403);
    }
}

//! Scoped binary skill downloads with canonical Cube authorization before and after IO.
use crate::http_server::HttpPrincipal;
use crate::{HttpMethod, HttpRequest, HttpResponse, MemOsHttpAdapter, MemoryIdentity};
use serde_json::{Value, json};
fn error(status: u16, message: &str) -> HttpResponse {
    HttpResponse {
        status,
        body: json!({"code":status,"message":message,"data":null}),
    }
}
fn authorization_error(cause: poem_db::DatabaseError) -> HttpResponse {
    match cause {
        poem_db::DatabaseError::InvalidInput(_) => error(403, "skill Cube access denied"),
        _ => error(500, "skill authorization failed"),
    }
}
pub(crate) fn is_route(path: &str) -> bool {
    path.split('?')
        .next()
        .is_some_and(|p| p.starts_with("/download/"))
}
fn query_identity(query: Option<&str>) -> Result<Option<MemoryIdentity>, HttpResponse> {
    let Some(query) = query.filter(|q| !q.is_empty()) else {
        return Ok(None);
    };
    let pairs = crate::http_scheduler::parameters(&format!("?{query}"))
        .map_err(|_| error(400, "invalid download query"))?;
    let mut fields = serde_json::Map::new();
    for (key, value) in pairs {
        let canonical = match key.as_str() {
            "identity" => "identity",
            "workspaceId" | "workspace_id" => "workspaceId",
            "cubeId" | "cube_id" | "mem_cube_id" => "cubeId",
            "userId" | "user_id" => "userId",
            "agentId" | "agent_id" => "agentId",
            "sessionId" | "session_id" => "sessionId",
            _ => return Err(error(400, "unknown download query field")),
        };
        if fields.insert(canonical.into(), json!(value)).is_some() {
            return Err(error(400, "duplicate download identity field"));
        }
    }
    let value = if let Some(identity) = fields.remove("identity") {
        if !fields.is_empty() {
            return Err(error(400, "conflicting download identity"));
        }
        serde_json::from_str(identity.as_str().unwrap())
            .map_err(|_| error(400, "invalid download identity"))?
    } else {
        Value::Object(fields)
    };
    let identity: MemoryIdentity =
        serde_json::from_value(value).map_err(|_| error(400, "invalid download identity"))?;
    identity
        .validate()
        .map_err(|_| error(400, "invalid download identity"))?;
    Ok(Some(identity))
}
fn filename(encoded: &str) -> Result<String, HttpResponse> {
    let mut bytes = Vec::new();
    let mut index = 0;
    let input = encoded.as_bytes();
    while index < input.len() {
        if input[index] == b'%' {
            if index + 2 >= input.len() {
                return Err(error(400, "invalid filename encoding"));
            }
            let hex = std::str::from_utf8(&input[index + 1..index + 3])
                .map_err(|_| error(400, "invalid filename encoding"))?;
            bytes.push(
                u8::from_str_radix(hex, 16).map_err(|_| error(400, "invalid filename encoding"))?,
            );
            index += 3;
        } else {
            bytes.push(input[index]);
            index += 1;
        }
    }
    let name = String::from_utf8(bytes).map_err(|_| error(400, "invalid filename UTF-8"))?;
    poem_memory::memos_skill_archive::safe_component(&name)
        .map_err(|_| error(400, "unsafe skill filename"))?;
    if !name.ends_with(".zip") {
        return Err(error(400, "skill download requires ZIP"));
    }
    Ok(name)
}
pub(crate) async fn handle(
    adapter: &MemOsHttpAdapter,
    request: &HttpRequest,
    principal: Option<&HttpPrincipal>,
) -> Result<Vec<u8>, HttpResponse> {
    if request.method != HttpMethod::Get {
        return Err(error(405, "method not allowed"));
    }
    if request.body.is_some() {
        return Err(error(400, "download identity belongs in query"));
    }
    let (path, query) = request
        .path
        .split_once('?')
        .map(|(p, q)| (p, Some(q)))
        .unwrap_or((&request.path, None));
    let parts = path
        .strip_prefix("/download/")
        .ok_or_else(|| error(404, "skill route not found"))?
        .split('/')
        .collect::<Vec<_>>();
    if parts.len() != 4 {
        return Err(error(
            400,
            "skill download requires workspace/Cube/user namespace",
        ));
    }
    let decode = |s: &str| {
        poem_cli::memos_skill_files::decode_scope_component(s)
            .map_err(|_| error(400, "invalid skill namespace"))
    };
    let workspace = decode(parts[0])?;
    let cube = decode(parts[1])?;
    let user = decode(parts[2])?;
    let name = filename(parts[3])?;
    let supplied = query_identity(query)?;
    let identity = if let Some(principal) = principal {
        if principal.workspace_id != workspace
            || principal.user_id.as_deref() != Some(user.as_str())
            || !principal.cube_ids.contains(&cube)
        {
            return Err(error(403, "skill namespace outside authenticated scope"));
        }
        let identity = MemoryIdentity {
            workspace_id: workspace.clone(),
            cube_id: cube.clone(),
            user_id: Some(user.clone()),
            agent_id: principal.agent_id.clone(),
            session_id: None,
        };
        if supplied.as_ref().is_some_and(|i| {
            i.workspace_id != identity.workspace_id
                || i.cube_id != identity.cube_id
                || i.user_id != identity.user_id
                || i.agent_id != identity.agent_id
        }) {
            return Err(error(
                403,
                "download query conflicts with authenticated scope",
            ));
        }
        supplied.unwrap_or(identity)
    } else {
        supplied.ok_or_else(|| error(403, "download identity required"))?
    };
    if identity.workspace_id != workspace
        || identity.cube_id != cube
        || identity.user_id.as_deref() != Some(user.as_str())
    {
        return Err(error(403, "download identity does not match namespace"));
    }
    identity
        .validate()
        .map_err(|_| error(400, "invalid download identity"))?;
    let (api, context) = adapter
        .skill_download_bindings()
        .ok_or_else(|| error(503, "skill download runtime unavailable"))?;
    if workspace != poem_cli::memory::memory_workspace_id(&context.workspace_root) {
        return Err(error(403, "skill workspace mismatch"));
    }
    let store = api.sqlite_store();
    let access = identity.access();
    let authorized = || store.memos_cube_access(&access, &identity.cube_id);
    if !authorized().await.map_err(authorization_error)? {
        return Err(error(403, "skill Cube access denied"));
    }
    let bytes = tokio::task::spawn_blocking(move || {
        let binding = poem_cli::memos_reader_factory::bind_fast_multimodal(&context)?;
        let repository = poem_cli::memos_skill_files::LocalRepository::scoped(
            &binding, &workspace, &cube, &user,
        )?;
        repository.read_download(&name)
    })
    .await
    .map_err(|_| error(500, "skill read task failed"))?
    .map_err(|_| error(404, "skill archive unavailable"))?;
    if !authorized().await.map_err(authorization_error)? {
        return Err(error(403, "skill Cube access changed during read"));
    }
    Ok(bytes)
}

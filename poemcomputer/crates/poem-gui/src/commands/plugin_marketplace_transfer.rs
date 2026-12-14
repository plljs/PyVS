//! Private bounded transfers; cancellation cannot interrupt an already committed install.
use poem_tools::ToolExecutionControl;
use reqwest::{Response, StatusCode};
use std::{
    collections::BTreeMap,
    future::Future,
    path::Path,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;
use tokio::io::AsyncWriteExt;
struct Entry {
    control: ToolExecutionControl,
    committing: bool,
}
#[derive(Default)]
struct Registry {
    active: BTreeMap<String, Entry>,
    cancelled: BTreeMap<String, Instant>,
}
static TRANSFERS: OnceLock<Mutex<Registry>> = OnceLock::new();
fn registry() -> &'static Mutex<Registry> {
    TRANSFERS.get_or_init(Mutex::default)
}
fn valid_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 160
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_:.".contains(&c))
    {
        return Err("Invalid marketplace installation id".into());
    }
    Ok(())
}
pub(super) struct Lease {
    id: String,
    pub control: ToolExecutionControl,
}
impl Lease {
    pub fn start(id: String) -> Result<Self, String> {
        valid_id(&id)?;
        let mut registry = registry()
            .lock()
            .map_err(|_| "Marketplace transfer lock poisoned")?;
        registry
            .cancelled
            .retain(|_, at| at.elapsed() < Duration::from_secs(300));
        if registry.cancelled.contains_key(&id) {
            return Err("Marketplace installation cancelled".into());
        }
        if registry.active.contains_key(&id) {
            return Err("Marketplace installation already running".into());
        }
        if registry.active.len() >= 2 {
            return Err("Too many active marketplace installations (maximum 2)".into());
        }
        let control = ToolExecutionControl::new().with_context_id(&id);
        registry.active.insert(
            id.clone(),
            Entry {
                control: control.clone(),
                committing: false,
            },
        );
        Ok(Self { id, control })
    }
    pub fn begin_commit(&self) -> Result<(), String> {
        let mut registry = registry()
            .lock()
            .map_err(|_| "Marketplace transfer lock poisoned")?;
        let entry = registry
            .active
            .get_mut(&self.id)
            .ok_or("Marketplace installation expired")?;
        if entry.control.is_cancelled() {
            return Err("Marketplace installation cancelled before commit".into());
        }
        entry.committing = true;
        Ok(())
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.control.cancel();
        if let Ok(mut registry) = registry().lock() {
            registry.active.remove(&self.id);
        }
    }
}
pub(super) fn cancel(id: &str) -> Result<bool, String> {
    valid_id(id)?;
    let mut registry = registry()
        .lock()
        .map_err(|_| "Marketplace transfer lock poisoned")?;
    if let Some(entry) = registry.active.get(id) {
        if entry.committing {
            return Ok(false);
        }
        entry.control.cancel();
        return Ok(true);
    }
    // An immediately closed UI can send cancellation before the install task starts.
    registry
        .cancelled
        .retain(|_, at| at.elapsed() < Duration::from_secs(300));
    if registry.cancelled.len() >= 128 {
        if let Some(old) = registry
            .cancelled
            .iter()
            .min_by_key(|(_, at)| *at)
            .map(|(id, _)| id.clone())
        {
            registry.cancelled.remove(&old);
        }
    }
    registry.cancelled.insert(id.to_owned(), Instant::now());
    Ok(true)
}
async fn wait_cancel(control: &ToolExecutionControl) {
    loop {
        if control.is_cancelled() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
pub(super) async fn cancellable<T>(
    control: &ToolExecutionControl,
    work: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    if control.is_cancelled() {
        return Err("Marketplace installation cancelled".into());
    }
    tokio::select! {
        result=work => result,
        _=wait_cancel(control) => Err("Marketplace installation cancelled".into()),
    }
}
/// The temporary file is dropped on failure, cancellation and when the install finishes.
pub(super) async fn stage_response(
    mut response: Response,
    directory: &Path,
    limit: u64,
    expected_size: u64,
    control: &ToolExecutionControl,
) -> Result<NamedTempFile, String> {
    if response.status() != StatusCode::OK {
        return Err(format!(
            "Plugin package download failed with HTTP {}",
            response.status()
        ));
    }
    if expected_size > limit || response.content_length().is_some_and(|size| size > limit) {
        return Err("Plugin package exceeds download byte limit".into());
    }
    let staged = NamedTempFile::new_in(directory)
        .map_err(|e| format!("Cannot stage plugin download: {e}"))?;
    let mut output = tokio::fs::File::from_std(staged.reopen().map_err(|e| e.to_string())?);
    let mut count = 0u64;
    loop {
        let chunk = cancellable(control, async {
            response
                .chunk()
                .await
                .map_err(|e| format!("Plugin package download failed: {e}"))
        })
        .await?;
        let Some(chunk) = chunk else { break };
        count = count
            .checked_add(chunk.len() as u64)
            .filter(|size| *size <= limit)
            .ok_or("Plugin package exceeds download byte limit")?;
        cancellable(control, async {
            output.write_all(&chunk).await.map_err(|e| e.to_string())
        })
        .await?;
    }
    if expected_size > 0 && count != expected_size {
        return Err(format!(
            "Plugin package size mismatch: expected {expected_size}, got {count}"
        ));
    }
    output.flush().await.map_err(|e| e.to_string())?;
    output.sync_all().await.map_err(|e| e.to_string())?;
    drop(output);
    Ok(staged)
}
#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn response(
        body: Vec<u8>,
        declared: Option<usize>,
        slow: bool,
    ) -> (Response, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = [0; 4096];
            let _ = socket.read(&mut buffer).await;
            let length = declared
                .map(|n| format!("Content-Length: {n}\r\n"))
                .unwrap_or_default();
            if socket
                .write_all(
                    format!("HTTP/1.1 200 OK\r\n{length}Connection: close\r\n\r\n").as_bytes(),
                )
                .await
                .is_ok()
            {
                let _ = socket.write_all(&body).await;
                if slow {
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
                let _ = socket.shutdown().await;
            }
        });
        (
            reqwest::Client::builder()
                .no_proxy()
                .build()
                .unwrap()
                .get(url)
                .send()
                .await
                .unwrap(),
            server,
        )
    }
    #[tokio::test]
    async fn enforces_actual_limit_without_length_header_and_cleans_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        let (response, server) = response(vec![b'x'; 1024], None, false).await;
        assert!(
            stage_response(response, dir.path(), 64, 0, &ToolExecutionControl::new())
                .await
                .unwrap_err()
                .contains("limit")
        );
        server.await.unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
    #[tokio::test]
    async fn stages_exact_bytes_and_rejects_metadata_size_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let (response, server) = response(b"hello".to_vec(), None, false).await;
        let staged = stage_response(response, dir.path(), 64, 5, &ToolExecutionControl::new())
            .await
            .unwrap();
        server.await.unwrap();
        assert_eq!(std::fs::read(staged.path()).unwrap(), b"hello");
        drop(staged);
        let (response, server) = self::response(b"hello".to_vec(), None, false).await;
        assert!(
            stage_response(response, dir.path(), 64, 6, &ToolExecutionControl::new())
                .await
                .is_err()
        );
        server.await.unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
    #[tokio::test]
    async fn cancellation_interrupts_a_stalled_body_and_removes_staging() {
        let dir = tempfile::tempdir().unwrap();
        let (response, server) = response(vec![], None, true).await;
        let control = ToolExecutionControl::new();
        let canceller = control.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            canceller.cancel();
        });
        let outcome = tokio::time::timeout(
            Duration::from_secs(1),
            stage_response(response, dir.path(), 64, 0, &control),
        )
        .await
        .unwrap();
        assert!(outcome.unwrap_err().contains("cancelled"));
        server.abort();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
    #[test]
    fn commit_boundary_and_cancel_before_start_are_explicit() {
        let id = uuid::Uuid::new_v4().to_string();
        cancel(&id).unwrap();
        assert!(Lease::start(id).is_err());
        let id = uuid::Uuid::new_v4().to_string();
        let lease = Lease::start(id.clone()).unwrap();
        lease.begin_commit().unwrap();
        assert!(!cancel(&id).unwrap());
        assert!(!lease.control.is_cancelled());
        drop(lease);
        let id = uuid::Uuid::new_v4().to_string();
        let lease = Lease::start(id.clone()).unwrap();
        cancel(&id).unwrap();
        assert!(lease.begin_commit().is_err());
    }
}

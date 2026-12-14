use crate::{McpError, McpJsonRpcMessage, McpJsonRpcWireResponse};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::Mutex as AsyncMutex;
use tokio::sync::mpsc::{Receiver, Sender, channel, error::TrySendError};
use tokio::sync::oneshot;

#[derive(Debug)]
pub(crate) struct SseMessageRouter {
    generation: u64,
    state: Mutex<SseRouterState>,
    unsolicited_tx: Sender<McpJsonRpcMessage>,
    unsolicited_rx: Arc<AsyncMutex<Receiver<McpJsonRpcMessage>>>,
}

#[derive(Debug, Default)]
struct SseRouterState {
    waiters: HashMap<String, oneshot::Sender<Result<McpJsonRpcWireResponse, McpError>>>,
    disconnected: Option<String>,
}

impl SseMessageRouter {
    pub(crate) fn new(generation: u64, capacity: usize) -> Arc<Self> {
        let (unsolicited_tx, unsolicited_rx) = channel(capacity.max(1));
        Arc::new(Self {
            generation,
            state: Mutex::new(SseRouterState::default()),
            unsolicited_tx,
            unsolicited_rx: Arc::new(AsyncMutex::new(unsolicited_rx)),
        })
    }

    fn state(&self) -> MutexGuard<'_, SseRouterState> {
        self.state.lock().unwrap_or_else(|poisoned| {
            tracing::error!(
                generation = self.generation,
                "recovering poisoned SSE router state lock"
            );
            poisoned.into_inner()
        })
    }

    pub(crate) fn unsolicited_receiver(&self) -> Arc<AsyncMutex<Receiver<McpJsonRpcMessage>>> {
        Arc::clone(&self.unsolicited_rx)
    }

    pub(crate) fn register(
        self: &Arc<Self>,
        request_id: String,
    ) -> Result<SseResponseWaiter, McpError> {
        let mut state = self.state();
        if let Some(reason) = &state.disconnected {
            return Err(disconnected_error(self.generation, &reason));
        }
        if state.waiters.contains_key(&request_id) {
            return Err(McpError::InvalidInput {
                reason: format!(
                    "duplicate SSE request id in generation {}: {request_id}",
                    self.generation
                ),
            });
        }
        let (sender, receiver) = oneshot::channel();
        state.waiters.insert(request_id.clone(), sender);
        drop(state);
        Ok(SseResponseWaiter {
            request_id,
            generation: self.generation,
            router: Arc::clone(self),
            receiver,
        })
    }

    pub(crate) fn route_message(&self, message: McpJsonRpcMessage) -> Result<(), McpError> {
        match message {
            McpJsonRpcMessage::Response(response) => {
                let request_id = response.id.as_stable_string();
                let sender = self.state().waiters.remove(&request_id);
                if let Some(sender) = sender {
                    let _ = sender.send(Ok(response));
                }
                Ok(())
            }
            unsolicited => match self.unsolicited_tx.try_send(unsolicited) {
                Ok(()) => Ok(()),
                Err(TrySendError::Full(_)) => {
                    let reason = format!(
                        "SSE unsolicited queue saturated in generation {}",
                        self.generation
                    );
                    self.disconnect(reason.clone());
                    Err(disconnected_error(self.generation, &reason))
                }
                Err(TrySendError::Closed(_)) => {
                    let reason = format!(
                        "SSE unsolicited queue closed in generation {}",
                        self.generation
                    );
                    self.disconnect(reason.clone());
                    Err(disconnected_error(self.generation, &reason))
                }
            },
        }
    }

    pub(crate) fn disconnect(&self, reason: impl Into<String>) {
        let reason = reason.into();
        let (reason, waiters) = {
            let mut state = self.state();
            let stable_reason = state.disconnected.get_or_insert(reason).clone();
            let waiters = state
                .waiters
                .drain()
                .map(|(_, sender)| sender)
                .collect::<Vec<_>>();
            (stable_reason, waiters)
        };
        for sender in waiters {
            let _ = sender.send(Err(disconnected_error(self.generation, &reason)));
        }
    }

    fn unregister(&self, request_id: &str) {
        self.state().waiters.remove(request_id);
    }

    #[cfg(test)]
    fn waiter_count(&self) -> usize {
        self.state().waiters.len()
    }
}

pub(crate) struct SseResponseWaiter {
    request_id: String,
    generation: u64,
    router: Arc<SseMessageRouter>,
    receiver: oneshot::Receiver<Result<McpJsonRpcWireResponse, McpError>>,
}

impl SseResponseWaiter {
    pub(crate) async fn receive(&mut self) -> Result<McpJsonRpcWireResponse, McpError> {
        (&mut self.receiver).await.map_err(|_| McpError::Io {
            context: "SSE response waiter closed".to_string(),
            description: format!(
                "generation {} request {} lost its response route",
                self.generation, self.request_id
            ),
        })?
    }
}

impl Drop for SseResponseWaiter {
    fn drop(&mut self) {
        self.router.unregister(&self.request_id);
    }
}

fn disconnected_error(generation: u64, reason: &str) -> McpError {
    McpError::Io {
        context: "SSE generation disconnected".to_string(),
        description: format!("generation {generation}: {reason}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{McpJsonRpcWireNotification, McpJsonRpcWireResponse};
    use futures::future::join_all;
    use serde_json::json;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Barrier;
    use std::thread;
    use std::time::Duration;

    #[tokio::test]
    async fn routes_thirty_two_out_of_order_responses_without_loss() {
        let router = SseMessageRouter::new(7, 32);
        let mut waiters = Vec::new();
        for index in 0..32 {
            waiters.push(router.register(format!("request-{index}")).unwrap());
        }
        for index in (0..32).rev() {
            router
                .route_message(McpJsonRpcMessage::Response(McpJsonRpcWireResponse::ok(
                    format!("request-{index}"),
                    json!({"index": index}),
                )))
                .unwrap();
        }
        let responses = join_all(waiters.iter_mut().map(SseResponseWaiter::receive)).await;
        for (index, response) in responses.into_iter().enumerate() {
            assert_eq!(response.unwrap().result.unwrap()["index"], index);
        }
        assert_eq!(router.waiter_count(), 0);
    }

    #[tokio::test]
    async fn dropped_waiter_unregisters_without_affecting_other_requests() {
        let router = SseMessageRouter::new(8, 4);
        let cancelled = router.register("cancelled".to_string()).unwrap();
        let mut active = router.register("active".to_string()).unwrap();
        drop(cancelled);
        assert_eq!(router.waiter_count(), 1);
        router
            .route_message(McpJsonRpcMessage::Response(McpJsonRpcWireResponse::ok(
                "cancelled",
                json!({"ignored": true}),
            )))
            .unwrap();
        router
            .route_message(McpJsonRpcMessage::Response(McpJsonRpcWireResponse::ok(
                "active",
                json!({"ok": true}),
            )))
            .unwrap();
        assert_eq!(active.receive().await.unwrap().result.unwrap()["ok"], true);
    }

    #[tokio::test]
    async fn disconnect_fans_out_same_generation_failure_and_rejects_new_waiters() {
        let router = SseMessageRouter::new(9, 4);
        let mut first = router.register("first".to_string()).unwrap();
        let mut second = router.register("second".to_string()).unwrap();
        router.disconnect("stream EOF");
        for error in [
            first.receive().await.unwrap_err(),
            second.receive().await.unwrap_err(),
        ] {
            assert!(error.to_string().contains("generation 9"));
            assert!(error.to_string().contains("stream EOF"));
        }
        assert!(router.register("late".to_string()).is_err());
    }

    #[tokio::test]
    async fn preserves_unsolicited_messages_for_elicitation_dispatch() {
        let router = SseMessageRouter::new(10, 2);
        router
            .route_message(McpJsonRpcMessage::Notification(
                McpJsonRpcWireNotification::new("notifications/progress", Some(json!({"n": 1}))),
            ))
            .unwrap();
        let receiver = router.unsolicited_receiver();
        let message = receiver.lock().await.recv().await.unwrap();
        assert!(matches!(message, McpJsonRpcMessage::Notification(_)));
    }

    #[tokio::test]
    async fn duplicate_registration_preserves_original_response_route() {
        let router = SseMessageRouter::new(11, 2);
        let mut original = router.register("same-id".to_string()).unwrap();
        assert!(router.register("same-id".to_string()).is_err());

        router
            .route_message(McpJsonRpcMessage::Response(McpJsonRpcWireResponse::ok(
                "same-id",
                json!({"delivered": true}),
            )))
            .unwrap();
        assert_eq!(
            original.receive().await.unwrap().result.unwrap()["delivered"],
            true
        );
    }

    #[tokio::test]
    async fn concurrent_disconnect_and_registration_never_strands_waiter() {
        const REGISTRATIONS: usize = 32;
        let router = SseMessageRouter::new(12, REGISTRATIONS);
        let barrier = Arc::new(Barrier::new(REGISTRATIONS + 1));
        let mut threads = Vec::new();
        for index in 0..REGISTRATIONS {
            let router = Arc::clone(&router);
            let barrier = Arc::clone(&barrier);
            threads.push(thread::spawn(move || {
                barrier.wait();
                router.register(format!("request-{index}"))
            }));
        }

        barrier.wait();
        router.disconnect("simultaneous disconnect");
        for thread in threads {
            if let Ok(mut waiter) = thread.join().unwrap() {
                let result = tokio::time::timeout(Duration::from_secs(1), waiter.receive())
                    .await
                    .expect("registered waiter must be resolved by disconnect");
                assert!(result.is_err());
            }
        }
        assert_eq!(router.waiter_count(), 0);
    }

    #[tokio::test]
    async fn router_recovers_poisoned_state_and_disconnects_waiters() {
        let router = SseMessageRouter::new(13, 2);
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _state = router.state.lock().expect("initial router state lock");
            panic!("poison router state");
        }));

        let mut waiter = router.register("after-poison".to_string()).unwrap();
        router.disconnect("shutdown");
        assert!(waiter.receive().await.is_err());
        assert!(router.register("late".to_string()).is_err());
    }
}

//! One process-wide Ctrl-C handler with scoped subscriptions.

use std::sync::{Arc, Mutex, OnceLock, Weak};

type Callback = dyn Fn() + Send + Sync + 'static;

struct Subscription {
    callback: Mutex<Option<Box<Callback>>>,
}

#[derive(Default)]
struct Dispatcher {
    callbacks: Mutex<Vec<Weak<Subscription>>>,
}

impl Dispatcher {
    fn subscribe(&self, callback: impl Fn() + Send + Sync + 'static) -> InterruptRegistration {
        let callback = Arc::new(Subscription {
            callback: Mutex::new(Some(Box::new(callback))),
        });
        let mut callbacks = self.callbacks.lock().unwrap_or_else(|e| e.into_inner());
        callbacks.retain(|entry| entry.strong_count() > 0);
        callbacks.push(Arc::downgrade(&callback));
        InterruptRegistration { callback }
    }

    fn dispatch(&self) {
        let callbacks: Vec<_> = self
            .callbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .rev() // Active query recovery runs before process-level cancellation.
            .filter_map(Weak::upgrade)
            .collect();
        // Never hold the registry lock while running subscribers. A failed
        // recovery write must not prevent the cancellation subscriber running.
        for callback in callbacks {
            let callback = callback.callback.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(callback) = callback.as_ref() {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback()));
            }
        }
    }
}

/// Keeps a signal subscriber alive for the current operation only.
pub struct InterruptRegistration {
    callback: Arc<Subscription>,
}

impl Drop for InterruptRegistration {
    fn drop(&mut self) {
        // A dispatch that already took a snapshot must also see this removal.
        // Wait for any in-flight callback before the owning query is destroyed.
        self.callback
            .callback
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
}

static DISPATCHER: OnceLock<Dispatcher> = OnceLock::new();
static INSTALLED: OnceLock<Result<(), String>> = OnceLock::new();

/// Register a callback without installing a second OS handler. Drop the return
/// value when the operation ends so later signals cannot affect old sessions.
pub fn register_interrupt_handler(
    callback: impl Fn() + Send + Sync + 'static,
) -> std::io::Result<InterruptRegistration> {
    INSTALLED
        .get_or_init(|| {
            ctrlc::set_handler(|| DISPATCHER.get_or_init(Dispatcher::default).dispatch())
                .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(|error| std::io::Error::other(error.clone()))?;
    Ok(DISPATCHER
        .get_or_init(Dispatcher::default)
        .subscribe(callback))
}

#[cfg(test)]
pub(crate) fn dispatch_for_test() {
    DISPATCHER.get_or_init(Dispatcher::default).dispatch();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn scoped_subscriptions_receive_interrupts_without_stale_sessions() {
        let dispatcher = Dispatcher::default();
        let count = Arc::new(AtomicUsize::new(0));
        for _ in 0..3 {
            let count_for_callback = count.clone();
            let registration = dispatcher.subscribe(move || {
                count_for_callback.fetch_add(1, Ordering::SeqCst);
            });
            dispatcher.dispatch();
            drop(registration);
            dispatcher.dispatch();
        }
        assert_eq!(count.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn removal_after_dispatch_snapshot_still_disables_the_callback() {
        let dispatcher = Dispatcher::default();
        let pending = Arc::new(Mutex::new(None::<InterruptRegistration>));
        let count = Arc::new(AtomicUsize::new(0));
        let output = count.clone();
        *pending.lock().unwrap() = Some(dispatcher.subscribe(move || {
            output.fetch_add(1, Ordering::SeqCst);
        }));
        let pending_for_callback = pending.clone();
        let _first = dispatcher.subscribe(move || {
            pending_for_callback.lock().unwrap().take();
        });
        dispatcher.dispatch();
        assert_eq!(count.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn one_failed_callback_does_not_block_other_subscribers() {
        let dispatcher = Dispatcher::default();
        let count = Arc::new(AtomicUsize::new(0));
        let output = count.clone();
        let _active = dispatcher.subscribe(move || {
            output.fetch_add(1, Ordering::SeqCst);
        });
        let _failed = dispatcher.subscribe(|| panic!("test callback"));
        dispatcher.dispatch();
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }
}

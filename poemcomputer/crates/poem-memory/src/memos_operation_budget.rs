//! Per-operation budget shared by add/search/dream callers.
//!
//! `BudgetScope` is intentionally synchronous and thread-local. Callers that
//! cross an async boundary must capture a `BudgetContext` and install it on
//! the worker thread with `run`; the scope itself is not carried by `.await`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperationBudget {
    pub max_llm_calls: u32,
    pub max_tokens: u32,
    pub llm_calls: u32,
    pub tokens: u32,
}

impl OperationBudget {
    pub fn new(max_llm_calls: u32, max_tokens: u32) -> Result<Self, String> {
        if max_llm_calls == 0 || max_tokens == 0 {
            return Err("operation budget limits must be positive".into());
        }
        Ok(Self {
            max_llm_calls,
            max_tokens,
            llm_calls: 0,
            tokens: 0,
        })
    }

    pub fn reserve(&mut self, estimated_tokens: u32) -> bool {
        if self.llm_calls >= self.max_llm_calls
            || estimated_tokens > self.max_tokens.saturating_sub(self.tokens)
        {
            return false;
        }
        self.llm_calls += 1;
        self.tokens += estimated_tokens;
        true
    }
}

/// A synchronous operation scope shared by nested model calls on its worker.
/// A new worker must establish its own scope before invoking providers.
#[derive(Debug)]
struct BudgetState {
    budget: OperationBudget,
    exceeded: bool,
}
thread_local! {
    static CURRENT: std::cell::RefCell<Option<std::sync::Arc<std::sync::Mutex<BudgetState>>>> = const { std::cell::RefCell::new(None) };
}
#[derive(Clone)]
pub struct BudgetContext(std::sync::Arc<std::sync::Mutex<BudgetState>>);
impl BudgetContext {
    /// Propagate an operation budget into a synchronous recall worker.
    pub fn run<T>(&self, run: impl FnOnce() -> T) -> T {
        let previous = CURRENT.with(|current| current.replace(Some(self.0.clone())));
        let _guard = BudgetScope {
            state: self.0.clone(),
            previous,
            _thread: std::marker::PhantomData,
        };
        run()
    }
}

pub struct BudgetScope {
    state: std::sync::Arc<std::sync::Mutex<BudgetState>>,
    previous: Option<std::sync::Arc<std::sync::Mutex<BudgetState>>>,
    // The scope must be dropped on the thread that installed it.
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}
impl BudgetScope {
    pub fn capture() -> Option<BudgetContext> {
        CURRENT.with(|current| current.borrow().clone().map(BudgetContext))
    }

    pub fn enter(max_calls: u32, max_tokens: u32) -> Result<Self, String> {
        let budget = OperationBudget::new(max_calls, max_tokens)?;
        CURRENT.with(|current| {
            let previous = current.borrow().clone();
            let state = previous.clone().unwrap_or_else(|| {
                std::sync::Arc::new(std::sync::Mutex::new(BudgetState {
                    budget,
                    exceeded: false,
                }))
            });
            *current.borrow_mut() = Some(state.clone());
            Ok(Self {
                state,
                previous,
                _thread: std::marker::PhantomData,
            })
        })
    }
    pub fn snapshot(&self) -> (OperationBudget, bool) {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        (state.budget, state.exceeded)
    }
}
impl Drop for BudgetScope {
    fn drop(&mut self) {
        CURRENT.with(|current| *current.borrow_mut() = self.previous.take());
    }
}
pub fn reserve_current(estimated_tokens: u32) -> Result<(), String> {
    CURRENT.with(|current| {
        if let Some(state) = current.borrow().as_ref() {
            let mut state = state
                .lock()
                .map_err(|_| "MemOS operation budget unavailable")?;
            if !state.budget.reserve(estimated_tokens) {
                state.exceeded = true;
                return Err("MemOS operation budget exceeded".into());
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captured_budget_is_shared_across_worker_threads() {
        let scope = BudgetScope::enter(1, 10).unwrap();
        let context = BudgetScope::capture().unwrap();
        std::thread::spawn(move || context.run(|| reserve_current(10)))
            .join()
            .unwrap()
            .unwrap();
        assert!(reserve_current(1).is_err());
        assert_eq!(scope.snapshot().0.llm_calls, 1);
    }

    #[test]
    fn nested_scopes_share_limits_and_restore_after_drop() {
        let outer = BudgetScope::enter(2, 100).unwrap();
        reserve_current(40).unwrap();
        {
            let nested = BudgetScope::enter(99, 9999).unwrap();
            reserve_current(40).unwrap();
            assert!(reserve_current(1).is_err());
            assert_eq!(nested.snapshot().0.llm_calls, 2);
        }
        assert!(outer.snapshot().1);
        drop(outer);
        let fresh = BudgetScope::enter(1, 1).unwrap();
        reserve_current(1).unwrap();
        assert!(!fresh.snapshot().1);
    }

    #[test]
    fn budget_stops_calls_and_tokens() {
        let mut budget = OperationBudget::new(2, 100).unwrap();
        assert!(budget.reserve(60));
        assert!(!budget.reserve(50));
        assert!(budget.reserve(40));
        assert!(!budget.reserve(1));
    }
}

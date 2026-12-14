//! Regression test: a client that sends its next `tools/call` the moment it reads the previous
//! answer must never be refused with "another computer-use tool request is active".

use crate::computer_use::{
    ComputerUseRuntime, ComputerUseToolCallOutput, run_computer_use_mcp_stdio_loop_with_server_requests,
};
use crate::jsonrpc::McpJsonRpcId;
use crate::server_requests::ServerRequestHub;
use serde_json::Value;
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

/// Releases the next request only once the previous answer has been written.
struct PacedReader {
    lines: std::vec::IntoIter<String>,
    answered: mpsc::Receiver<()>,
    first: bool,
}

impl std::io::Read for PacedReader {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        Ok(0)
    }
}

impl BufRead for PacedReader {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        Ok(&[])
    }
    fn consume(&mut self, _: usize) {}
    fn read_line(&mut self, buf: &mut String) -> std::io::Result<usize> {
        if !self.first {
            let _ = self.answered.recv_timeout(Duration::from_secs(5));
        }
        self.first = false;
        match self.lines.next() {
            Some(line) => {
                buf.push_str(&line);
                buf.push('\n');
                Ok(line.len() + 1)
            }
            None => Ok(0),
        }
    }
}

/// Signals once per complete line written, and keeps everything written.
struct SignalWriter {
    tx: mpsc::Sender<()>,
    out: Arc<Mutex<Vec<u8>>>,
}

impl Write for SignalWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.out.lock().unwrap().extend_from_slice(bytes);
        if bytes.contains(&b'\n') {
            let _ = self.tx.send(());
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Releases its slot a little *late* when the guard drops, which is exactly the window the fix
/// closes: the answer must not be sent while the slot is still held.
struct SlowRelease {
    active: Mutex<Option<McpJsonRpcId>>,
}

impl ComputerUseRuntime for SlowRelease {
    fn call_tool(&self, _: &str, _: &Value) -> ComputerUseToolCallOutput {
        ComputerUseToolCallOutput::text("ok")
    }
    fn begin_tool_request(&self, id: &McpJsonRpcId) -> Result<(), String> {
        let mut active = self.active.lock().unwrap();
        if active.is_some() {
            return Err("another computer-use tool request is active".into());
        }
        *active = Some(id.clone());
        Ok(())
    }
    fn finish_tool_request(&self, id: &McpJsonRpcId) {
        std::thread::sleep(Duration::from_millis(15));
        let mut active = self.active.lock().unwrap();
        if active.as_ref() == Some(id) {
            *active = None;
        }
    }
}

#[test]
fn the_slot_is_free_before_the_answer_is_sent() {
    let calls = 20;
    let lines: Vec<String> = (0..calls)
        .map(|i| {
            format!(r#"{{"jsonrpc":"2.0","id":{i},"method":"tools/call","params":{{"name":"x","arguments":{{}}}}}}"#)
        })
        .collect();
    let (tx, rx) = mpsc::channel();
    let out = Arc::new(Mutex::new(Vec::new()));
    let reader = PacedReader { lines: lines.into_iter(), answered: rx, first: true };
    let writer = SignalWriter { tx, out: out.clone() };
    run_computer_use_mcp_stdio_loop_with_server_requests(
        reader,
        writer,
        &SlowRelease { active: Mutex::new(None) },
        &ServerRequestHub::new(),
    )
    .unwrap();
    let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
    assert_eq!(text.lines().count(), calls, "every call gets exactly one answer");
    assert!(
        !text.contains("another computer-use tool request is active"),
        "a back-to-back call was refused as busy:\n{text}"
    );
}

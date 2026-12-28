//! stdout is the LSP stream: every byte the server writes there must be part
//! of a `Content-Length` frame. Logs belong on stderr.

use std::io::{Read, Write};
use std::process::{Command, Stdio};

fn frame(body: &str) -> Vec<u8> {
    format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

#[test]
fn stdout_holds_nothing_but_frames() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_crush-lsp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn crush-lsp");
    {
        let mut stdin = child.stdin.take().unwrap();
        for body in [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#,
            r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#,
            r#"{"jsonrpc":"2.0","method":"exit"}"#,
        ] {
            stdin.write_all(&frame(body)).unwrap();
        }
        // Dropping stdin closes it, which is when tower-lsp stops.
    }
    let mut out = Vec::new();
    child.stdout.take().unwrap().read_to_end(&mut out).unwrap();
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    assert!(child.wait().unwrap().success());

    // Walk the frames; anything that is not a header + body is stray output.
    let mut rest = &out[..];
    let mut frames = 0;
    while !rest.is_empty() {
        let text = String::from_utf8_lossy(rest);
        let header_end = text
            .find("\r\n\r\n")
            .unwrap_or_else(|| panic!("stray stdout: {text:?}"));
        let header = &text[..header_end];
        let len: usize = header
            .strip_prefix("Content-Length: ")
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or_else(|| panic!("stray stdout before a frame: {header:?}"));
        rest = &rest[header_end + 4 + len..];
        frames += 1;
    }
    assert!(frames >= 2, "initialize and shutdown replies, got {frames}");
    assert!(
        err.contains("Starting crush-lsp"),
        "logs on stderr: {err:?}"
    );
    assert!(!err.contains('\u{1b}'), "no colour codes in the log");
}

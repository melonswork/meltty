//! Helpers shared by the integration tests: a spawned PTY whose output is
//! collected on a reader thread.

#![allow(dead_code, reason = "each test binary uses a different subset")]

use std::io;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use meltty_pty::{ExitStatus, Program, Pty, ReadEnd, SpawnOptions};
use parking_lot::{Condvar, Mutex};

/// Generous timeout: CI machines can be slow.
pub const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct Output {
    bytes: Mutex<Vec<u8>>,
    grew: Condvar,
}

pub struct Session {
    pub pty: Option<Pty>,
    pub output: Arc<Output>,
    pub reader: Option<JoinHandle<io::Result<ReadEnd>>>,
    pub exit: Receiver<ExitStatus>,
}

/// Options running `/bin/sh -c script`.
pub fn sh_options(script: &str) -> SpawnOptions {
    SpawnOptions {
        program: Program::Command {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
        },
        ..SpawnOptions::default()
    }
}

/// Spawns `/bin/sh -c script`.
pub fn sh(script: &str) -> Session {
    spawn(&sh_options(script))
}

pub fn spawn(options: &SpawnOptions) -> Session {
    let (exit_tx, exit) = mpsc::channel();
    let (pty, reader) = Pty::spawn(options, move |status| {
        let _ = exit_tx.send(status);
    })
    .expect("spawn");
    let output = Arc::new(Output::default());
    let sink = Arc::clone(&output);
    let reader = thread::spawn(move || {
        reader.run(|chunk| {
            sink.bytes.lock().extend_from_slice(chunk);
            sink.grew.notify_all();
        })
    });
    Session {
        pty: Some(pty),
        output,
        reader: Some(reader),
        exit,
    }
}

impl Session {
    pub fn pty(&self) -> &Pty {
        self.pty.as_ref().expect("pty still open")
    }

    /// Everything read so far, lossily decoded.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.output.bytes.lock()).into_owned()
    }

    /// Waits until the output contains `needle`, returning all output.
    #[track_caller]
    pub fn wait_for(&self, needle: &str) -> String {
        self.wait_until(|text| text.contains(needle))
            .unwrap_or_else(|| panic!("timed out waiting for {needle:?}, got {:?}", self.text()))
    }

    /// Waits until `done` accepts the output.
    pub fn wait_until(&self, done: impl Fn(&str) -> bool) -> Option<String> {
        let deadline = Instant::now() + TIMEOUT;
        let mut bytes = self.output.bytes.lock();
        loop {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            if done(&text) {
                return Some(text);
            }
            if self
                .output
                .grew
                .wait_until(&mut bytes, deadline)
                .timed_out()
            {
                return None;
            }
        }
    }

    /// Waits for the exit callback.
    #[track_caller]
    pub fn wait_exit(&self) -> ExitStatus {
        self.exit
            .recv_timeout(TIMEOUT)
            .expect("child exit reported")
    }

    /// Waits for the reader thread to finish.
    #[track_caller]
    pub fn join_reader(&mut self) -> ReadEnd {
        let reader = self.reader.take().expect("reader joined once");
        let deadline = Instant::now() + TIMEOUT;
        while !reader.is_finished() {
            assert!(Instant::now() < deadline, "reader thread did not end");
            thread::sleep(Duration::from_millis(5));
        }
        reader.join().expect("reader panicked").expect("read error")
    }
}

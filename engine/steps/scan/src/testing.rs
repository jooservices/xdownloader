//! A runner that answers from a script, so the scanners are tested without a program.
use crate::run::{Output, RunError, Runner};
use async_trait::async_trait;
use std::{collections::HashMap, ffi::OsString, path::Path, sync::Mutex};
use tokio::sync::watch;
use xd_core::control::Stop;

type Answer = Result<Output, RunError>;

pub(crate) struct FakeRunner {
    answers: HashMap<String, Answer>,
    calls: Mutex<Vec<String>>,
}
impl FakeRunner {
    /// Answers by the file name of the program; an unknown program is missing.
    pub(crate) fn new(script: &[(&str, Answer)]) -> Self {
        Self {
            answers: script
                .iter()
                .map(|(name, answer)| (name.to_string(), answer.clone()))
                .collect(),
            calls: Mutex::default(),
        }
    }
    /// The programs that were started, one entry per start, without repeats of the same candidate folder.
    pub(crate) fn calls(&self) -> Vec<String> {
        let mut calls = self.calls.lock().unwrap().clone();
        calls.dedup();
        calls
    }
}
#[async_trait]
impl Runner for FakeRunner {
    async fn run(&self, program: &Path, _args: &[OsString], _stop: Stop) -> Answer {
        let name = program.file_name().unwrap().to_string_lossy().into_owned();
        self.calls.lock().unwrap().push(name.clone());
        self.answers
            .get(&name)
            .cloned()
            .unwrap_or(Err(RunError::Missing))
    }
}

pub(crate) fn said(text: &str, code: i32) -> Answer {
    Ok(Output {
        code: Some(code),
        stdout: text.into(),
    })
}

pub(crate) fn idle() -> (watch::Sender<bool>, Stop) {
    let (tx, rx) = watch::channel(false);
    (tx, Stop(rx))
}

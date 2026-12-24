//! The step: reads the setting, scans every finished file, tells the store and the log.
use crate::{ClamAv, Defender, Finding, Scanner, probe::infected};
use async_trait::async_trait;
use std::{path::PathBuf, sync::Arc};
use xd_core::step::{Step, StepContext, StepError};

/// The setting `scan` of the module library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The start value: nothing is scanned.
    Off,
    /// Microsoft Defender.
    Defender,
    /// ClamAV.
    ClamAv,
    /// The scanner that belongs to the system: Defender on Windows, ClamAV elsewhere.
    Auto,
}
impl Mode {
    /// The word of the setting; `None` for a word that does not exist.
    pub fn from_setting(word: &str) -> Option<Self> {
        match word {
            "off" => Some(Self::Off),
            "defender" => Some(Self::Defender),
            "clamav" => Some(Self::ClamAv),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }
}

/// What is stored with the download after a scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanState {
    /// A scanner looked at every file and found nothing.
    Clean,
    /// A scanner found a virus; opening the file then needs the decision of the user.
    Infected {
        /// Name of the virus.
        name: String,
    },
    /// No scanner is installed. The file is not clean, only not scanned.
    None,
}
impl ScanState {
    /// The word the store and the API use.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Infected { .. } => "infected",
            Self::None => "none",
        }
    }
}

/// Where the setting comes from; the module library gives it when it is wired.
#[async_trait]
pub trait ScanSettings: Send + Sync {
    /// The value now, read at every run so a change counts at once.
    async fn mode(&self) -> Mode;
}

/// Where the result goes; the store of the download and the log give it when it is wired.
#[async_trait]
pub trait ScanSink: Send + Sync {
    /// Keeps the result with the download.
    async fn record(&self, download: &str, state: &ScanState);
    /// Writes a code to the log of the download, for example `scan.no_scanner`.
    async fn log(&self, download: &str, code: &str);
}

/// Scans the files of a finished download. It never changes or deletes them.
pub struct ScanStep {
    settings: Arc<dyn ScanSettings>,
    sink: Arc<dyn ScanSink>,
    defender: Arc<dyn Scanner>,
    clamav: Arc<dyn Scanner>,
    prefer_defender: bool,
}
impl ScanStep {
    /// `prefer_defender` decides what `Mode::Auto` means.
    pub fn new(
        settings: Arc<dyn ScanSettings>,
        sink: Arc<dyn ScanSink>,
        defender: Arc<dyn Scanner>,
        clamav: Arc<dyn Scanner>,
        prefer_defender: bool,
    ) -> Self {
        Self {
            settings,
            sink,
            defender,
            clamav,
            prefer_defender,
        }
    }
    /// The real scanners of the computer.
    pub fn system(settings: Arc<dyn ScanSettings>, sink: Arc<dyn ScanSink>) -> Self {
        Self::new(
            settings,
            sink,
            Arc::new(Defender),
            Arc::new(ClamAv),
            cfg!(windows),
        )
    }

    async fn scanner(&self) -> Option<&Arc<dyn Scanner>> {
        match self.settings.mode().await {
            Mode::Off => None,
            Mode::Defender => Some(&self.defender),
            Mode::ClamAv => Some(&self.clamav),
            Mode::Auto if self.prefer_defender => Some(&self.defender),
            Mode::Auto => Some(&self.clamav),
        }
    }

    /// Scans until the first virus or the first missing scanner. `None`: every file is clean.
    async fn look(
        &self,
        scanner: &dyn Scanner,
        files: &[PathBuf],
        cx: &StepContext<'_>,
    ) -> Result<ScanState, StepError> {
        for file in files {
            match scanner.scan(file, cx.stop.clone()).await? {
                Finding::Clean => {}
                Finding::Infected { name } => return Ok(ScanState::Infected { name }),
                Finding::NoScanner => return Ok(ScanState::None),
            }
        }
        Ok(ScanState::Clean)
    }
}

#[async_trait]
impl Step for ScanStep {
    fn id(&self) -> &str {
        "scan"
    }

    async fn run(
        &self,
        files: Vec<PathBuf>,
        _options: &serde_json::Value,
        cx: StepContext<'_>,
    ) -> Result<Vec<PathBuf>, StepError> {
        let Some(scanner) = self.scanner().await else {
            return Ok(files);
        };
        if files.is_empty() {
            return Ok(files);
        }
        let id = &cx.download.id;
        let state = match self.look(scanner.as_ref(), &files, &cx).await {
            Ok(state) => state,
            Err(error) => {
                self.sink.log(id, &error.failure.code).await;
                return Err(error);
            }
        };
        self.sink.record(id, &state).await;
        match state {
            ScanState::Clean => Ok(files),
            ScanState::None => {
                self.sink.log(id, "scan.no_scanner").await;
                Ok(files)
            }
            ScanState::Infected { name } => Err(infected(&name)),
        }
    }
}

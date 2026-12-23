//! Shared fakes for the contract tests. Each integration test includes this module.

use async_trait::async_trait;
use bytes::Bytes;
use std::sync::Arc;
use xd_core::control::{
    Budget, ControlError, Desired, Downloads, Failure, New, Page, Query, Secret, SecretError,
    Secrets, Snapshot,
};
use xd_core::files::{FileHandle, Files, OnExisting, Place, Removal};
use xd_core::lane::{Endpoint, Lane, LaneError, Lanes, Stream};
use xd_core::source::{Request, SourceError, Workspace};

/// Commands these fakes never serve. Plain `fn`s match what `async_trait` generates.
macro_rules! unused_commands {
    () => {
        fn hold<'a, 'b, 'async_trait>(
            &'a self,
            _: &'b str,
            _: xd_core::control::Failure,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<(), xd_core::control::ControlError>>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'a: 'async_trait,
            'b: 'async_trait,
            Self: Sync + 'async_trait,
        {
            Box::pin(async move { unreachable!() })
        }
        fn clear<'a, 'b, 'c, 'async_trait>(
            &'a self,
            _: &'b str,
            _: &'c str,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<(), xd_core::control::ControlError>>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'a: 'async_trait,
            'b: 'async_trait,
            'c: 'async_trait,
            Self: Sync + 'async_trait,
        {
            Box::pin(async move { unreachable!() })
        }
        fn patch<'a, 'b, 'async_trait>(
            &'a self,
            _: &'b str,
            _: xd_core::control::Patch,
            _: Option<u64>,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<(), xd_core::control::ControlError>>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'a: 'async_trait,
            'b: 'async_trait,
            Self: Sync + 'async_trait,
        {
            Box::pin(async move { unreachable!() })
        }
        fn remove<'a, 'b, 'async_trait>(
            &'a self,
            _: &'b str,
            _: Option<xd_core::files::Removal>,
            _: Option<u64>,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<(), xd_core::control::ControlError>>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'a: 'async_trait,
            'b: 'async_trait,
            Self: Sync + 'async_trait,
        {
            Box::pin(async move { unreachable!() })
        }
    };
}

macro_rules! resting_workspace {
    () => {
        fn read_at<'a, 'async_trait>(
            &'a self,
            _: usize,
            _: u64,
            _: u32,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<bytes::Bytes, xd_core::source::SourceError>>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'a: 'async_trait,
            Self: Sync + 'async_trait,
        {
            Box::pin(async move { unreachable!() })
        }
        fn finished<'a, 'async_trait>(
            &'a self,
            _: usize,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<(), xd_core::source::SourceError>>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'a: 'async_trait,
            Self: Sync + 'async_trait,
        {
            Box::pin(async move { Ok(()) })
        }
        fn save_state<'a, 'async_trait>(
            &'a self,
            _: u32,
            _: bytes::Bytes,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<(), xd_core::source::SourceError>>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'a: 'async_trait,
            Self: Sync + 'async_trait,
        {
            Box::pin(async move { Ok(()) })
        }
    };
}

#[derive(Clone)]
pub struct NoLane;

pub struct One<T>(pub T);

#[async_trait]
impl<T: Lane + Clone + 'static> Lanes for One<T> {
    fn allowed(&self) -> Vec<Arc<dyn Lane>> {
        vec![Arc::new(self.0.clone())]
    }
    async fn changed(&self) {
        std::future::pending().await
    }
}

#[async_trait]
impl Lane for NoLane {
    fn id(&self) -> &str {
        "none"
    }
    async fn lookup(&self, _: &str) -> Result<Option<Vec<std::net::IpAddr>>, LaneError> {
        Err(LaneError::Refused)
    }
    async fn connect(&self, _: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        Err(LaneError::Refused)
    }
}

pub struct NoFiles;

#[async_trait]
impl Files for NoFiles {
    async fn create(&self, _: &Place, _: Option<u64>) -> Result<Box<dyn FileHandle>, Failure> {
        Err(Failure::new("disk.denied"))
    }
    async fn open(&self, _: &Place) -> Result<Box<dyn FileHandle>, Failure> {
        Err(Failure::new("disk.denied"))
    }
    async fn publish(&self, _: &Place, _: &Place, _: OnExisting) -> Result<Place, Failure> {
        Err(Failure::new("disk.denied"))
    }
    async fn remove(&self, _: &Place, _: Removal) -> Result<(), Failure> {
        Err(Failure::new("disk.denied"))
    }
    async fn free(&self, _: &str) -> Result<u64, Failure> {
        Ok(0)
    }
}

pub struct NoSecrets;

#[async_trait]
impl Secrets for NoSecrets {
    async fn open(&self, _: &str) -> Result<Secret, SecretError> {
        Err(SecretError::Missing)
    }
    async fn put(&self, n: &str, _: Secret) -> Result<String, SecretError> {
        Ok(n.into())
    }
    async fn remove(&self, _: &str) -> Result<(), SecretError> {
        Ok(())
    }
}

pub struct Free;

#[async_trait]
impl Budget for Free {
    async fn take(&self, w: u32) -> u32 {
        w
    }
}

pub fn link(l: &str) -> Request {
    Request {
        link: l.into(),
        ..Default::default()
    }
}

/// Touches every shared fake so each test crate really uses this module.
pub fn anchor() {
    std::hint::black_box(One(NoLane));
    std::hint::black_box(NoFiles);
    std::hint::black_box(NoSecrets);
    std::hint::black_box(Free);
    std::hint::black_box(link("a"));
    std::hint::black_box(Host);
}

/// Keeps the shared method bodies compiled in every test crate.
struct Host;

#[async_trait]
impl Downloads for Host {
    async fn add(&self, _: New) -> Result<String, ControlError> {
        unreachable!()
    }
    async fn set(&self, _: &str, _: Desired, _: Option<u64>) -> Result<(), ControlError> {
        unreachable!()
    }
    unused_commands!();
    async fn get(&self, _: &str) -> Option<Snapshot> {
        None
    }
    async fn list(&self, _: Query) -> Page {
        unreachable!()
    }
}

#[async_trait]
impl Workspace for Host {
    async fn write_at(&self, _: usize, _: u64, _: Bytes) -> Result<(), SourceError> {
        unreachable!()
    }
    resting_workspace!();
}

mod drive;

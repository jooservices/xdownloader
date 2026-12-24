//! What the modules get until the real parts exist: every call answers `engine.not_ready`.
use async_trait::async_trait;
use xd_core::control::{Secret, SecretError, Secrets};

/// The store of passwords, before `platform/secrets` exists.
pub(crate) struct NoSecrets;

#[async_trait]
impl Secrets for NoSecrets {
    async fn open(&self, _reference: &str) -> Result<Secret, SecretError> {
        Err(SecretError::Locked)
    }
    async fn put(&self, _name: &str, _secret: Secret) -> Result<String, SecretError> {
        Err(SecretError::Locked)
    }
    async fn remove(&self, _reference: &str) -> Result<(), SecretError> {
        Err(SecretError::Locked)
    }
}

/// Stand-ins for the tests of the modules, which need no download and no disk.
#[cfg(test)]
pub(crate) mod stubs {
    use async_trait::async_trait;
    use xd_core::control::{
        ControlError, Desired, Downloads, Failure, New, Page, Patch, Query, Snapshot,
    };
    use xd_core::files::{FileHandle, Files, OnExisting, Place, Removal};

    const CODE: &str = "engine.not_ready";

    fn denied() -> ControlError {
        ControlError::Denied { code: CODE.into() }
    }

    fn failure() -> Failure {
        Failure::new(CODE)
    }

    /// Commands to the core that is not built yet.
    pub(crate) struct NoDownloads;

    #[async_trait]
    impl Downloads for NoDownloads {
        async fn add(&self, _new: New) -> Result<String, ControlError> {
            Err(denied())
        }
        async fn set(&self, _: &str, _: Desired, _: Option<u64>) -> Result<(), ControlError> {
            Err(denied())
        }
        async fn hold(&self, _id: &str, _reason: Failure) -> Result<(), ControlError> {
            Err(denied())
        }
        async fn clear(&self, _id: &str, _code: &str) -> Result<(), ControlError> {
            Err(denied())
        }
        async fn patch(&self, _: &str, _: Patch, _: Option<u64>) -> Result<(), ControlError> {
            Err(denied())
        }
        async fn remove(
            &self,
            _: &str,
            _: Option<Removal>,
            _: Option<u64>,
        ) -> Result<(), ControlError> {
            Err(denied())
        }
        async fn get(&self, _id: &str) -> Option<Snapshot> {
            None
        }
        async fn list(&self, _query: Query) -> Page {
            Page::default()
        }
    }

    /// The disk, before `platform/files` exists.
    pub(crate) struct NoFiles;

    #[async_trait]
    impl Files for NoFiles {
        async fn create(&self, _: &Place, _: Option<u64>) -> Result<Box<dyn FileHandle>, Failure> {
            Err(failure())
        }
        async fn open(&self, _at: &Place) -> Result<Box<dyn FileHandle>, Failure> {
            Err(failure())
        }
        async fn publish(&self, _: &Place, _: &Place, _: OnExisting) -> Result<Place, Failure> {
            Err(failure())
        }
        async fn remove(&self, _at: &Place, _how: Removal) -> Result<(), Failure> {
            Err(failure())
        }
        async fn free(&self, _root: &str) -> Result<u64, Failure> {
            Err(failure())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::stubs::{NoDownloads, NoFiles};
    use super::*;
    use xd_core::control::{ControlError, Desired, Downloads, Failure, New, Patch, Query};
    use xd_core::files::{Files, OnExisting, Place, Removal};

    const CODE: &str = "engine.not_ready";

    fn failure() -> Failure {
        Failure::new(CODE)
    }

    fn denied_error() -> ControlError {
        ControlError::Denied { code: CODE.into() }
    }

    #[tokio::test]
    async fn every_call_says_not_ready() {
        let d = NoDownloads;
        let denied = Err(denied_error());
        assert_eq!(d.set("a", Desired::Running, None).await, denied);
        assert_eq!(d.add(New::default()).await, Err(denied_error()));
        assert_eq!(d.patch("a", Patch::default(), None).await, denied);
        assert_eq!(d.hold("a", failure()).await, denied);
        assert_eq!(d.clear("a", "x").await, denied);
        assert_eq!(d.remove("a", None, None).await, denied);
        assert!(d.get("a").await.is_none());
        assert!(d.list(Query::default()).await.items.is_empty());
        let f = NoFiles;
        let at = Place {
            root: "r".into(),
            path: "p".into(),
        };
        assert_eq!(f.free("r").await.unwrap_err(), failure());
        assert!(f.create(&at, None).await.is_err());
        assert!(f.open(&at).await.is_err());
        assert!(f.publish(&at, &at, OnExisting::Ask).await.is_err());
        assert!(f.remove(&at, Removal::Trash).await.is_err());
        let s = NoSecrets;
        assert_eq!(s.open("a").await.unwrap_err(), SecretError::Locked);
        assert_eq!(s.remove("a").await, Err(SecretError::Locked));
        assert!(s.put("a", Secret("x".into())).await.is_err());
    }
}

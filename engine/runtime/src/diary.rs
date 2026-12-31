//! Records download state changes in the insight diary (`insight_log`) in the same transaction
//! as the state change itself.
use std::sync::Arc;

use async_trait::async_trait;
use rusqlite::Connection;
use xd_core::control::{Event, Failure, Snapshot, State};
use xd_core::resume::Mark;
use xd_core::supervisor::Keep;
use xd_store_kit::StoreError;

use crate::store::{SqliteDownloads, failure_of};

/// Wraps the download store so every persisted state transition is recorded in `insight_log`.
pub(crate) struct Diary {
    store: Arc<SqliteDownloads>,
}

impl Diary {
    pub(crate) fn new(store: Arc<SqliteDownloads>) -> Self {
        Self { store }
    }
}

fn record_change(
    tx: &Connection,
    id: &str,
    before: Option<State>,
    state: State,
    failure: Option<&Failure>,
) -> Result<(), StoreError> {
    if before.is_none() {
        return xd_insight::store::log::note_in(tx, id, "added", &[]);
    }
    if before == Some(state) {
        return Ok(());
    }
    match state {
        State::Running => xd_insight::store::log::note_in(tx, id, "started", &[]),
        State::Paused => xd_insight::store::log::note_in(tx, id, "paused", &[]),
        State::Completed => xd_insight::store::log::note_in(tx, id, "completed", &[]),
        State::Failed => {
            if let Some(failure) = failure {
                let values: Vec<(&str, String)> = failure
                    .values
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.clone()))
                    .collect();
                xd_insight::store::log::note_in(tx, id, &failure.code, &values)?;
            }
            xd_insight::store::log::note_in(tx, id, "failed", &[])
        }
        State::Queued | State::Held => Ok(()),
    }
}

#[async_trait]
impl Keep for Diary {
    async fn save(
        &self,
        download: &Snapshot,
        mark: Option<&Mark>,
        events: &[Event],
    ) -> Result<(), Failure> {
        let id = download.id.clone();
        let state = download.state;
        let failure = download.failure.clone();
        self.store
            .put_from_supervisor(download, mark, events, move |tx, before| {
                record_change(tx, &id, before, state, failure.as_ref())
            })
            .await
            .map_err(failure_of)
    }
}

#[cfg(test)]
mod tests {
    use xd_core::control::{Desired, Plan, Target};
    use xd_core::source::Request;
    use xd_insight::store::log::read;
    use xd_store_kit::Pool;

    use super::*;

    fn snapshot(id: &str, state: State, failure: Option<Failure>) -> Snapshot {
        Snapshot {
            id: id.to_owned(),
            name: "a.bin".to_owned(),
            target: Target::default(),
            request: Request {
                link: "https://example.com/a.bin".to_owned(),
                ..Request::default()
            },
            desired: Desired::Running,
            state,
            hold: None,
            paused_by: None,
            done: 0,
            size: Some(100),
            owner: "local".to_owned(),
            by: "user".to_owned(),
            group: None,
            plan: Plan::default(),
            failure,
            added_at: 1,
            revision: 1,
        }
    }

    async fn setup() -> (tempfile::TempDir, Pool, Arc<SqliteDownloads>, Diary) {
        let dir = tempfile::tempdir().unwrap();
        let pool = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
        let store = Arc::new(SqliteDownloads::open(pool.clone()).await.unwrap());
        xd_insight::prepare(&pool).await.unwrap();
        (dir, pool, store.clone(), Diary::new(store))
    }

    #[tokio::test]
    async fn diary_records_state_transitions_and_ignores_unchanged_or_unlogged_states() {
        let (_dir, pool, _store, diary) = setup().await;
        let id = "dl_1";
        let added = snapshot(id, State::Queued, None);
        let event = Event::Changed {
            id: id.to_owned(),
            revision: 1,
        };
        diary
            .save(&added, None, std::slice::from_ref(&event))
            .await
            .unwrap();
        diary
            .save(&snapshot(id, State::Queued, None), None, &[])
            .await
            .unwrap();
        diary
            .save(&snapshot(id, State::Held, None), None, &[])
            .await
            .unwrap();
        diary
            .save(&snapshot(id, State::Queued, None), None, &[])
            .await
            .unwrap();
        diary
            .save(&snapshot(id, State::Running, None), None, &[])
            .await
            .unwrap();
        // Same state (e.g. Probed / Checkpoint) adds no second entry.
        diary
            .save(&snapshot(id, State::Running, None), None, &[])
            .await
            .unwrap();
        diary
            .save(&snapshot(id, State::Paused, None), None, &[])
            .await
            .unwrap();
        diary
            .save(&snapshot(id, State::Running, None), None, &[])
            .await
            .unwrap();
        let busy = Failure::new("source.busy").with("retry_after", 7);
        diary
            .save(&snapshot(id, State::Failed, Some(busy)), None, &[])
            .await
            .unwrap();
        diary
            .save(&snapshot(id, State::Running, None), None, &[])
            .await
            .unwrap();
        diary
            .save(&snapshot(id, State::Failed, None), None, &[])
            .await
            .unwrap();
        diary
            .save(&snapshot(id, State::Completed, None), None, &[])
            .await
            .unwrap();

        let page = read(&pool, id, None).await.unwrap();
        let codes: Vec<&str> = page.items.iter().map(|e| e.code.as_str()).collect();
        assert_eq!(
            codes,
            [
                "added",
                "started",
                "paused",
                "started",
                "source.busy",
                "failed",
                "started",
                "failed",
                "completed",
            ]
        );
        assert_eq!(
            page.items[4].values.get("retry_after").map(String::as_str),
            Some("7")
        );

        let paused = snapshot("dl_paused", State::Paused, None);
        diary.save(&paused, None, &[]).await.unwrap();
        let paused_log = read(&pool, "dl_paused", None).await.unwrap();
        let paused_codes: Vec<&str> = paused_log.items.iter().map(|e| e.code.as_str()).collect();
        assert_eq!(paused_codes, ["added"]);
    }

    #[tokio::test]
    async fn diary_does_not_record_when_store_save_fails() {
        let (_dir, pool, _store, diary) = setup().await;
        pool.write(|tx| {
            tx.execute_batch(
                "CREATE TRIGGER refuse BEFORE INSERT ON core_download \
                 BEGIN SELECT RAISE(ABORT, 'refused'); END",
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let err = diary
            .save(&snapshot("dl_fail", State::Running, None), None, &[])
            .await
            .unwrap_err();
        assert_eq!(err.code, "store.failed");
        assert!(read(&pool, "dl_fail", None).await.unwrap().items.is_empty());
    }

    #[tokio::test]
    async fn a_refused_insight_log_insert_rolls_back_add_and_save() {
        let (_dir, pool, store, diary) = setup().await;
        let kept = snapshot("dl_existing", State::Queued, None);
        let event = Event::Changed {
            id: kept.id.clone(),
            revision: 1,
        };
        diary
            .save(&kept, None, std::slice::from_ref(&event))
            .await
            .unwrap();

        pool.write(|tx| {
            tx.execute_batch(
                "CREATE TRIGGER refuse_log BEFORE INSERT ON insight_log \
                 BEGIN SELECT RAISE(ABORT, 'log refused'); END",
            )?;
            Ok(())
        })
        .await
        .unwrap();

        let added = snapshot("dl_new", State::Queued, None);
        let add_event = Event::Changed {
            id: added.id.clone(),
            revision: 1,
        };
        let add_err = diary
            .save(&added, None, std::slice::from_ref(&add_event))
            .await
            .unwrap_err();
        assert_eq!(add_err.code, "store.failed");
        assert!(store.one("dl_new").await.unwrap().is_none());

        let save_err = diary
            .save(&snapshot("dl_existing", State::Running, None), None, &[])
            .await
            .unwrap_err();
        assert_eq!(save_err.code, "store.failed");
        assert_eq!(
            store.one("dl_existing").await.unwrap().unwrap().state,
            State::Queued
        );

        let fail_err = diary
            .save(
                &snapshot(
                    "dl_existing",
                    State::Failed,
                    Some(Failure::new("source.busy")),
                ),
                None,
                &[],
            )
            .await
            .unwrap_err();
        assert_eq!(fail_err.code, "store.failed");
        assert_eq!(
            store.one("dl_existing").await.unwrap().unwrap().state,
            State::Queued
        );
    }

    #[tokio::test]
    async fn corrupted_previous_state_or_missing_download_table_rolls_back_save() {
        let (_dir, pool, store, diary) = setup().await;
        let row = snapshot("dl_bad", State::Queued, None);
        store.put(&row, None, None).await.unwrap();
        pool.write(|tx| {
            tx.execute(
                "UPDATE core_download SET state = 'mystery' WHERE id = 'dl_bad'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let damaged = diary
            .save(&snapshot("dl_bad", State::Running, None), None, &[])
            .await
            .unwrap_err();
        assert_eq!(damaged.code, "store.damaged");
        assert!(read(&pool, "dl_bad", None).await.unwrap().items.is_empty());

        pool.write(|tx| {
            tx.execute_batch("DROP TABLE core_download")?;
            Ok(())
        })
        .await
        .unwrap();
        let missing = diary
            .save(&snapshot("dl_bad", State::Running, None), None, &[])
            .await
            .unwrap_err();
        assert_eq!(missing.code, "store.failed");
    }
}

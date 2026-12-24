//! What waits for one client: the messages that are not sent yet.
//!
//! The buffer holds 256 messages. When it is full, the oldest progress that waits is dropped to make
//! room. When only events wait and a new event comes, the buffer is closed: the client reads what is
//! in it, the connection ends, and the client comes back with the number of the last event it got.

use std::collections::{HashSet, VecDeque};
use std::future::poll_fn;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use axum::response::sse::Event as Frame;

/// Messages that may wait for one client.
const BUFFER: usize = 256;

/// One message for a client.
#[derive(Clone, Debug)]
pub(super) enum Message {
    /// A stored event, with its number.
    Event { id: i64, data: Arc<str> },
    /// The newest progress as one array.
    Progress { data: Arc<str> },
}

impl Message {
    pub(super) fn event(id: i64, data: Arc<str>) -> Self {
        Self::Event { id, data }
    }

    pub(super) fn progress(data: Arc<str>) -> Self {
        Self::Progress { data }
    }

    fn is_progress(&self) -> bool {
        matches!(self, Self::Progress { .. })
    }

    /// Is it news for a client that has every event up to `floor`? Progress always is.
    fn after(&self, floor: i64) -> bool {
        match self {
            Self::Event { id, .. } => *id > floor,
            Self::Progress { .. } => true,
        }
    }

    /// The message as the server-sent event of the API: events have the number of the stored
    /// event as `id`, progress has none.
    pub(super) fn frame(self) -> Frame {
        match self {
            Self::Event { id, data } => Frame::default()
                .id(id.to_string())
                .event("event")
                .data(&*data),
            Self::Progress { data } => Frame::default().event("progress").data(&*data),
        }
    }
}

/// The buffer of one client and the kinds of stored events it wants.
pub(super) struct Mailbox {
    kinds: Option<HashSet<String>>,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    queue: VecDeque<Message>,
    /// Events up to this number are not for this client: it has them or reads them from the store.
    floor: i64,
    waker: Option<Waker>,
    closed: bool,
}

impl Inner {
    /// Takes the message when the buffer allows it. Gives the reader that has to wake up.
    fn admit(&mut self, message: Message) -> Option<Waker> {
        if self.closed || !message.after(self.floor) {
            return None;
        }
        if self.queue.len() >= BUFFER && !self.make_room() {
            self.refuse(&message);
            return None;
        }
        self.queue.push_back(message);
        self.waker.take()
    }

    /// Drops the oldest progress that waits. `false` when only events wait.
    fn make_room(&mut self) -> bool {
        match self.queue.iter().position(Message::is_progress) {
            Some(oldest) => {
                self.queue.remove(oldest);
                true
            }
            None => false,
        }
    }

    /// The buffer is full of events. New progress is dropped; a new event ends the connection.
    /// No reader is parked: a parked reader means an empty buffer.
    fn refuse(&mut self, message: &Message) {
        self.closed |= !message.is_progress();
    }
}

fn wake(waker: Option<Waker>) {
    if let Some(waker) = waker {
        waker.wake();
    }
}

impl Mailbox {
    /// A buffer for a client that wants these kinds of stored events, or every kind.
    pub(super) fn new(kinds: Option<HashSet<String>>) -> Self {
        Self {
            kinds,
            inner: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic of another holder poisons the lock; the messages are still sound.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Does the client want this kind of stored event? Progress is not an event of a kind.
    pub(super) fn wants(&self, kind: &str) -> bool {
        self.kinds.as_ref().is_none_or(|kinds| kinds.contains(kind))
    }

    /// From now on events up to `floor` are not taken, and those that wait are dropped.
    pub(super) fn start_after(&self, floor: i64) {
        let mut inner = self.lock();
        inner.floor = floor;
        inner.queue.retain(|message| message.after(floor));
    }

    /// Puts a message in the buffer, or drops something as the rules of the buffer say.
    pub(super) fn push(&self, message: Message) {
        let waker = self.lock().admit(message);
        wake(waker);
    }

    /// Nothing comes any more. The reader gets what waits and then the end.
    pub(super) fn close(&self) {
        let mut inner = self.lock();
        inner.closed = true;
        let waker = inner.waker.take();
        drop(inner);
        wake(waker);
    }

    fn poll_next(&self, cx: &mut Context<'_>) -> Poll<Option<Message>> {
        let mut inner = self.lock();
        match inner.queue.pop_front() {
            Some(message) => Poll::Ready(Some(message)),
            None if inner.closed => Poll::Ready(None),
            None => {
                inner.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }

    /// The next message; `None` when the buffer is closed and empty.
    pub(super) async fn next(&self) -> Option<Message> {
        poll_fn(|cx| self.poll_next(cx)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> Arc<str> {
        Arc::from("[]")
    }

    fn event(id: i64) -> Message {
        Message::event(id, data())
    }

    fn progress() -> Message {
        Message::progress(data())
    }

    fn ready(mailbox: &Mailbox) -> Poll<Option<Message>> {
        mailbox.poll_next(&mut Context::from_waker(Waker::noop()))
    }

    fn numbers(mailbox: &Mailbox) -> Vec<Option<i64>> {
        std::iter::from_fn(|| match ready(mailbox) {
            Poll::Ready(Some(Message::Event { id, .. })) => Some(Some(id)),
            Poll::Ready(Some(Message::Progress { .. })) => Some(None),
            _ => None,
        })
        .collect()
    }

    fn all() -> Mailbox {
        Mailbox::new(None)
    }

    #[test]
    fn a_full_buffer_drops_the_oldest_progress_for_a_new_message() {
        let mailbox = all();
        mailbox.push(event(1));
        (0..BUFFER - 1).for_each(|_| mailbox.push(progress()));
        mailbox.push(event(2));
        mailbox.push(progress());
        let sent = numbers(&mailbox);
        assert_eq!(sent.len(), BUFFER);
        assert_eq!(sent.first(), Some(&Some(1)));
        assert_eq!(sent.iter().flatten().count(), 2);
        assert!(!mailbox.lock().closed);
    }

    #[test]
    fn a_new_event_at_a_buffer_of_events_closes_it_and_what_waits_is_still_read() {
        let mailbox = all();
        (1..=BUFFER as i64).for_each(|id| mailbox.push(event(id)));
        mailbox.push(event(1000));
        mailbox.push(event(1001));
        assert!(mailbox.lock().closed);
        let sent: Vec<i64> = numbers(&mailbox).into_iter().flatten().collect();
        assert_eq!(sent, (1..=BUFFER as i64).collect::<Vec<_>>());
        assert!(matches!(ready(&mailbox), Poll::Ready(None)));
    }

    #[test]
    fn new_progress_at_a_buffer_of_events_is_dropped_and_nothing_closes() {
        let mailbox = all();
        (1..=BUFFER as i64).for_each(|id| mailbox.push(event(id)));
        mailbox.push(progress());
        assert!(!mailbox.lock().closed);
        assert_eq!(numbers(&mailbox).iter().flatten().count(), BUFFER);
    }

    #[test]
    fn events_up_to_the_floor_are_not_taken() {
        let mailbox = all();
        mailbox.start_after(5);
        for message in [event(4), event(5), progress(), event(6)] {
            mailbox.push(message);
        }
        assert_eq!(numbers(&mailbox), [None, Some(6)]);
    }

    #[test]
    fn the_floor_drops_the_events_that_wait_and_keeps_progress() {
        let mailbox = all();
        for message in [event(2), progress(), event(9), event(5)] {
            mailbox.push(message);
        }
        mailbox.start_after(5);
        assert_eq!(numbers(&mailbox), [None, Some(9)]);
    }

    #[test]
    fn a_closed_buffer_takes_nothing() {
        let mailbox = all();
        mailbox.close();
        mailbox.push(event(1));
        assert!(matches!(ready(&mailbox), Poll::Ready(None)));
    }

    #[test]
    fn a_reader_that_waits_is_woken_by_a_message_and_by_the_close() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::task::Wake;

        struct Count(AtomicUsize);
        impl Wake for Count {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        let count = Arc::new(Count(AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&count));
        let mailbox = all();
        let mut cx = Context::from_waker(&waker);
        assert!(mailbox.poll_next(&mut cx).is_pending());
        mailbox.push(progress());
        assert_eq!(count.0.load(Ordering::SeqCst), 1);
        assert!(mailbox.poll_next(&mut cx).is_ready());
        assert!(mailbox.poll_next(&mut cx).is_pending());
        mailbox.close();
        assert_eq!(count.0.load(Ordering::SeqCst), 2);
        assert!(matches!(mailbox.poll_next(&mut cx), Poll::Ready(None)));
    }

    #[test]
    fn a_mailbox_wants_every_kind_or_the_kinds_it_was_given() {
        let few = Mailbox::new(Some(HashSet::from(["completed".to_string()])));
        assert!(all().wants("module"));
        assert!(few.wants("completed"));
        assert!(!few.wants("failed"));
    }

    #[test]
    fn a_panic_while_the_buffer_is_held_does_not_break_it() {
        let mailbox = Arc::new(all());
        let other = Arc::clone(&mailbox);
        let _ = std::thread::spawn(move || {
            let _guard = other.lock();
            panic!("poison");
        })
        .join();
        mailbox.push(event(1));
        assert_eq!(numbers(&mailbox), [Some(1)]);
    }
}

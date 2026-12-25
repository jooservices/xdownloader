//! The real adapter of Linux against a private freedesktop notification service.
//!
//! The service is in this file and listens on a socket of its own, so no desktop is needed and the bus of the user is never touched.
//! The address of the bus is set before any thread exists, so this target has its own `main` instead of the test harness.
//! Other systems have no such service to fake: their adapters are tested with the script in `src/tests.rs`.

#[cfg(target_os = "linux")]
mod linux {
    use futures_lite::StreamExt;
    use std::collections::HashMap;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use xd_platform_notify::{Notice, Notifier, NotifyError, SystemNotifier};
    use zbus::{
        Connection, Guid, Message, MessageStream, OwnedVariant, block_on, connection::Builder,
    };

    const PATH: &str = "/org/freedesktop/Notifications";
    const INTERFACE: &str = "org.freedesktop.Notifications";
    const WAIT: Duration = Duration::from_secs(20);
    const ID: u32 = 7;

    /// What the service does with the next message.
    #[derive(Clone, Copy)]
    enum Mode {
        /// Shows it.
        Accept,
        /// The bus refuses the call.
        Deny,
        /// No service has the name of the notification service.
        Absent,
        /// The connection breaks before the handshake is done.
        Hangup,
    }

    /// What the user does with a message that is shown.
    #[derive(Clone, Copy, PartialEq)]
    enum Then {
        Nothing,
        Click,
        Close,
    }

    /// What the service was given.
    #[derive(Debug, PartialEq)]
    struct Shown {
        summary: String,
        body: String,
        actions: Vec<String>,
        sound: Option<String>,
        silent: Option<bool>,
    }

    enum Event {
        Shown(Shown),
        /// The program has let go of the connection.
        Gone,
    }

    struct Desk {
        plan: Mutex<(Mode, Then)>,
        events: Mutex<Sender<Event>>,
    }

    impl Desk {
        fn plan(&self, mode: Mode, then: Then) {
            *self.plan.lock().unwrap() = (mode, then);
        }

        fn tell(&self, event: Event) {
            self.events.lock().unwrap().send(event).unwrap();
        }
    }

    fn string(hints: &mut HashMap<String, OwnedVariant>, key: &str) -> Option<String> {
        hints
            .remove(key)
            .map(|value| String::try_from(value).unwrap())
    }

    fn flag(hints: &mut HashMap<String, OwnedVariant>, key: &str) -> Option<bool> {
        hints
            .remove(key)
            .map(|value| bool::try_from(value).unwrap())
    }

    type Call = (
        String,
        u32,
        String,
        String,
        String,
        Vec<String>,
        HashMap<String, OwnedVariant>,
        i32,
    );

    fn shown(message: &Message) -> Shown {
        let (_app, _replaces, _icon, summary, body, actions, mut hints, _timeout): Call =
            message.body().deserialize().unwrap();
        Shown {
            summary,
            body,
            actions,
            sound: string(&mut hints, "sound-name"),
            silent: flag(&mut hints, "suppress-sound"),
        }
    }

    async fn answer_notify(connection: &Connection, message: &Message, desk: &Desk, mode: Mode) {
        let header = message.header();
        match mode {
            Mode::Accept => {
                desk.tell(Event::Shown(shown(message)));
                connection.reply(&header, &ID).await.unwrap();
            }
            Mode::Deny => {
                let text = "Rejected send message";
                let name = "org.freedesktop.DBus.Error.AccessDenied";
                connection.reply_error(&header, name, &text).await.unwrap();
            }
            Mode::Absent | Mode::Hangup => {
                let text = "The name is not activatable";
                let name = "org.freedesktop.DBus.Error.ServiceUnknown";
                connection.reply_error(&header, name, &text).await.unwrap();
            }
        }
    }

    /// Says the same signal again and again until the program lets go: it may not be listening yet when the first comes.
    fn pump(connection: Connection, then: Then) {
        std::thread::spawn(move || {
            for _ in 0..400 {
                let sent = match then {
                    Then::Close => block_on(connection.emit_signal(
                        None::<()>,
                        PATH,
                        INTERFACE,
                        "NotificationClosed",
                        &(ID, 2_u32),
                    )),
                    _ => block_on(connection.emit_signal(
                        None::<()>,
                        PATH,
                        INTERFACE,
                        "ActionInvoked",
                        &(ID, "default"),
                    )),
                };
                if sent.is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        });
    }

    async fn serve_connection(stream: UnixStream, desk: &Desk, mode: Mode, then: Then) {
        let builder = Builder::unix_stream(stream).server(Guid::generate());
        let connection = builder.p2p().build().await.unwrap();
        let mut messages = MessageStream::from(&connection);
        let mut listening = 0;
        while let Some(Ok(message)) = messages.next().await {
            let header = message.header();
            match header.member().map(|member| member.as_str()) {
                Some("Hello") => connection.reply(&header, &":1.7").await.unwrap(),
                Some("Notify") => answer_notify(&connection, &message, desk, mode).await,
                Some("AddMatch") => {
                    connection.reply(&header, &()).await.unwrap();
                    listening += 1;
                    if listening == 2 && then != Then::Nothing {
                        pump(connection.clone(), then);
                    }
                }
                _ => {}
            }
        }
    }

    fn serve(stream: UnixStream, desk: &Desk) {
        let (mode, then) = *desk.plan.lock().unwrap();
        if let Mode::Hangup = mode {
            drop(stream);
        } else {
            block_on(serve_connection(stream, desk, mode, then));
        }
        desk.tell(Event::Gone);
    }

    fn notice(download: Option<&str>) -> Notice {
        Notice {
            title: "Download finished".into(),
            body: "report.pdf".into(),
            download: download.map(str::to_owned),
        }
    }

    fn next(events: &Receiver<Event>) -> Event {
        events.recv_timeout(WAIT).expect("the service said nothing")
    }

    fn was_shown(events: &Receiver<Event>) -> Shown {
        match next(events) {
            Event::Shown(shown) => shown,
            Event::Gone => panic!("the connection ended and nothing was shown"),
        }
    }

    fn was_dropped(events: &Receiver<Event>) {
        assert!(
            matches!(next(events), Event::Gone),
            "something more was shown"
        );
    }

    fn expected(actions: &[&str], sound: Option<&str>, silent: Option<bool>) -> Shown {
        Shown {
            summary: "Download finished".into(),
            body: "report.pdf".into(),
            actions: actions.iter().map(|action| (*action).to_owned()).collect(),
            sound: sound.map(str::to_owned),
            silent,
        }
    }

    /// A finished file shows one message with its name and a click on it opens the folder.
    async fn a_click_opens_the_folder_ac2(desk: &Desk, events: &Receiver<Event>) {
        desk.plan(Mode::Accept, Then::Click);
        let (clicked, opened) = channel();
        let notifier =
            SystemNotifier::new().on_click(move |id| clicked.send(id.to_owned()).unwrap());
        notifier.send(&notice(Some("dl_1"))).await.unwrap();
        let actions = ["default", "default"];
        assert_eq!(was_shown(events), expected(&actions, None, Some(true)));
        was_dropped(events);
        assert_eq!(opened.try_iter().collect::<Vec<_>>(), ["dl_1"]);
    }

    /// A message that the user closes without a click opens nothing.
    async fn a_closed_message_opens_nothing_ac2(desk: &Desk, events: &Receiver<Event>) {
        desk.plan(Mode::Accept, Then::Close);
        let (clicked, opened) = channel();
        let notifier =
            SystemNotifier::new().on_click(move |id| clicked.send(id.to_owned()).unwrap());
        notifier.send(&notice(Some("dl_1"))).await.unwrap();
        was_shown(events);
        was_dropped(events);
        assert_eq!(opened.try_iter().count(), 0);
    }

    /// Without a handler, or for a message about no download, nothing waits and nothing can be clicked.
    async fn a_message_nobody_can_click_offers_no_click_ac2(desk: &Desk, events: &Receiver<Event>) {
        desk.plan(Mode::Accept, Then::Nothing);
        SystemNotifier::new()
            .send(&notice(Some("dl_1")))
            .await
            .unwrap();
        assert_eq!(was_shown(events), expected(&[], None, Some(true)));
        was_dropped(events);
        let with_handler = SystemNotifier::new().on_click(|_| ());
        with_handler.send(&notice(None)).await.unwrap();
        assert_eq!(was_shown(events), expected(&[], None, Some(true)));
        was_dropped(events);
    }

    /// The sound comes with the message only when the setting says so.
    async fn the_sound_is_asked_for_only_when_wanted(desk: &Desk, events: &Receiver<Event>) {
        desk.plan(Mode::Accept, Then::Nothing);
        let notifier = SystemNotifier::new();
        notifier
            .sound
            .store(true, std::sync::atomic::Ordering::SeqCst);
        notifier.send(&notice(None)).await.unwrap();
        assert_eq!(was_shown(events), expected(&[], Some("complete"), None));
        was_dropped(events);
    }

    /// The bus refuses: the answer is `notify.blocked` with the name the bus gave, and nothing else fails.
    async fn a_refusal_of_the_system_is_blocked_ac1(desk: &Desk, events: &Receiver<Event>) {
        desk.plan(Mode::Deny, Then::Nothing);
        let error = SystemNotifier::new()
            .send(&notice(Some("dl_1")))
            .await
            .unwrap_err();
        let name = "org.freedesktop.DBus.Error.AccessDenied";
        assert_eq!(
            error,
            NotifyError::Blocked {
                detail: Some(name.into())
            }
        );
        assert_eq!(error.code(), "notify.blocked");
        was_dropped(events);
    }

    /// No service runs, or the bus breaks off: `notify.unavailable`.
    async fn no_service_is_unavailable(desk: &Desk, events: &Receiver<Event>) {
        desk.plan(Mode::Absent, Then::Nothing);
        let error = SystemNotifier::new().send(&notice(None)).await.unwrap_err();
        let name = "org.freedesktop.DBus.Error.ServiceUnknown";
        assert_eq!(
            error,
            NotifyError::Unavailable {
                detail: Some(name.into())
            }
        );
        was_dropped(events);
        desk.plan(Mode::Hangup, Then::Nothing);
        let error = SystemNotifier::new().send(&notice(None)).await.unwrap_err();
        assert_eq!(error.code(), "notify.unavailable");
        was_dropped(events);
    }

    /// The names the test runner lists; a runner such as nextest starts each of them as a program of its own with `--exact`.
    const NAMES: [&str; 6] = [
        "a_click_opens_the_folder_ac2",
        "a_closed_message_opens_nothing_ac2",
        "a_message_nobody_can_click_offers_no_click_ac2",
        "the_sound_is_asked_for_only_when_wanted",
        "a_refusal_of_the_system_is_blocked_ac1",
        "no_service_is_unavailable",
    ];

    /// What the command line asks for, in the words of the test harness.
    pub enum Ask {
        /// `--list`: print the names and stop.
        List,
        /// Run this one test (`--exact name`) or all of them.
        Run(Option<String>),
    }

    pub fn ask(args: &[String]) -> Ask {
        if args.iter().any(|arg| arg == "--list") {
            return Ask::List;
        }
        let exact = args.iter().position(|arg| arg == "--exact");
        Ask::Run(exact.and_then(|at| args.get(at + 1)).cloned())
    }

    /// The lines of `--list --format terse`; the `--ignored` list is empty because no test here is ignored.
    pub fn listing(args: &[String]) -> Vec<String> {
        if args.iter().any(|arg| arg == "--ignored") {
            return Vec::new();
        }
        NAMES.iter().map(|name| format!("{name}: test")).collect()
    }

    fn selected(only: &Option<String>, name: &str) -> bool {
        only.as_deref().is_none_or(|only| only == name)
    }

    pub fn run(only: &Option<String>) {
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("bus");
        let listener = UnixListener::bind(&socket).unwrap();
        let address = format!("unix:path={}", socket.display());
        // SAFETY: this is the start of the program and no thread exists yet; the threads below are started after this line.
        unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &address) };
        assert_eq!(std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap(), address);
        let (tell, events) = channel();
        let desk = Arc::new(Desk {
            plan: Mutex::new((Mode::Accept, Then::Nothing)),
            events: Mutex::new(tell),
        });
        let service = Arc::clone(&desk);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (desk, stream) = (Arc::clone(&service), stream.unwrap());
                std::thread::spawn(move || serve(stream, &desk));
            }
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (desk, events) = (&desk, &events);
            let [a, b, c, d, e, f] = NAMES;
            if selected(only, a) {
                a_click_opens_the_folder_ac2(desk, events).await;
                println!("ok - {a}");
            }
            if selected(only, b) {
                a_closed_message_opens_nothing_ac2(desk, events).await;
                println!("ok - {b}");
            }
            if selected(only, c) {
                a_message_nobody_can_click_offers_no_click_ac2(desk, events).await;
                println!("ok - {c}");
            }
            if selected(only, d) {
                the_sound_is_asked_for_only_when_wanted(desk, events).await;
                println!("ok - {d}");
            }
            if selected(only, e) {
                a_refusal_of_the_system_is_blocked_ac1(desk, events).await;
                println!("ok - {e}");
            }
            if selected(only, f) {
                no_service_is_unavailable(desk, events).await;
                println!("ok - {f}");
            }
        });
    }
}

#[cfg(target_os = "linux")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match linux::ask(&args) {
        linux::Ask::List => linux::listing(&args)
            .iter()
            .for_each(|line| println!("{line}")),
        linux::Ask::Run(only) => linux::run(&only),
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {}

//! The part of SMTP that sends one message: greeting, TLS, sign-in, one mail.
use crate::NotifyError;
use crate::link::{Link, Secure, open, unavailable, upgrade};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use xd_core::lane::{Lane, Stream};

/// The longest line of a reply that is read.
const LINE: u64 = 4096;

/// What the server said to one command: the code and the text of all its lines.
struct Reply {
    code: u16,
    text: String,
}

impl Reply {
    /// Done when the code is in the class that was expected (2 for ok, 3 for go on). A 5xx is a refusal; the rest passes with time.
    fn expect(self, class: u16) -> Result<(), NotifyError> {
        if self.code / 100 == class {
            return Ok(());
        }
        let detail = Some(self.text);
        Err(if self.code / 100 == 5 {
            NotifyError::Blocked { detail }
        } else {
            NotifyError::Unavailable { detail }
        })
    }
}

/// One conversation with a server.
struct Session {
    io: BufReader<Box<dyn Stream>>,
}

impl Session {
    fn new(stream: Box<dyn Stream>) -> Self {
        Self {
            io: BufReader::new(stream),
        }
    }

    /// One reply: lines `250-text` go on, a line `250 text` ends it.
    async fn read(&mut self) -> Result<Reply, NotifyError> {
        let mut text = String::new();
        loop {
            let mut line = String::new();
            (&mut self.io).take(LINE).read_line(&mut line).await?;
            let code = line.get(..3).and_then(|code| code.parse::<u16>().ok());
            let Some(code) = code.filter(|_| line.ends_with('\n')) else {
                return Err(unavailable("smtp.reply"));
            };
            let more = line.as_bytes().get(3) == Some(&b'-');
            let line = line.get(4..).unwrap_or_default().trim_end();
            text.push_str(line);
            if !more {
                return Ok(Reply { code, text });
            }
            text.push('\n');
        }
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), NotifyError> {
        let stream = self.io.get_mut();
        stream.write_all(bytes).await?;
        Ok(stream.flush().await?)
    }

    /// Sends one command line and returns the reply to it.
    async fn say(&mut self, line: &str) -> Result<Reply, NotifyError> {
        self.write(format!("{line}\r\n").as_bytes()).await?;
        self.read().await
    }

    /// Sends one command line; the reply must be in this class (2 for ok, 3 for go on).
    async fn command(&mut self, line: &str, class: u16) -> Result<(), NotifyError> {
        self.say(line).await?.expect(class)
    }

    /// The connection with the buffer given back; the server waits for us, so nothing is lost.
    fn into_stream(self) -> Box<dyn Stream> {
        self.io.into_inner()
    }
}

/// The login of the account and its password.
pub(crate) struct Account<'a> {
    pub(crate) user: &'a str,
    pub(crate) password: &'a str,
}

/// The text of a mail as the DATA command takes it: lines that start with a dot get one more, and the end is a line with a dot.
fn stuffed(mail: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(mail.len() + 8);
    let mut start = true;
    for &byte in mail.strip_suffix(b"\r\n").unwrap_or(mail) {
        out.extend(start.then_some(b'.').filter(|_| byte == b'.'));
        out.push(byte);
        start = byte == b'\n';
    }
    out.extend(b"\r\n.\r\n");
    out
}

/// Greeting, EHLO and, when it is asked for, the switch to TLS. The session comes back, because TLS is a new stream.
async fn hello(mut session: Session, link: &Link) -> Result<Session, NotifyError> {
    session.read().await?.expect(2)?;
    session.command("EHLO xdownloader", 2).await?;
    if link.secure != Secure::Starttls {
        return Ok(session);
    }
    session.command("STARTTLS", 2).await?;
    let mut secured = Session::new(upgrade(session.into_stream(), link).await?);
    secured.command("EHLO xdownloader", 2).await?;
    Ok(secured)
}

/// The sign-in, if there is an account.
async fn sign_in(session: &mut Session, account: Option<Account<'_>>) -> Result<(), NotifyError> {
    let Some(account) = account else {
        return Ok(());
    };
    let login = STANDARD.encode(format!("\0{}\0{}", account.user, account.password));
    session.command(&format!("AUTH PLAIN {login}"), 2).await
}

/// Sends one formatted mail from `from` to `to`.
///
/// The password is sent only over TLS; with [`Secure::Plain`] no sign-in is made.
pub(crate) async fn deliver(
    lane: &dyn Lane,
    link: &Link,
    account: Option<Account<'_>>,
    mail: (&str, &str, &[u8]),
) -> Result<(), NotifyError> {
    let (from, to, bytes) = mail;
    let mut session = hello(Session::new(open(lane, link).await?), link).await?;
    sign_in(&mut session, account).await?;
    session.command(&format!("MAIL FROM:<{from}>"), 2).await?;
    session.command(&format!("RCPT TO:<{to}>"), 2).await?;
    session.command("DATA", 3).await?;
    session.write(&stuffed(bytes)).await?;
    session.read().await?.expect(2)?;
    // The mail is accepted; a server that is gone before it answers QUIT does not undo that.
    let _ = session.say("QUIT").await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::stuffed;

    #[test]
    fn dots_at_the_start_of_a_line_are_doubled_and_the_end_is_marked() {
        assert_eq!(stuffed(b".a\r\nb\r\n.c\r\n"), b"..a\r\nb\r\n..c\r\n.\r\n");
        assert_eq!(stuffed(b"a.b"), b"a.b\r\n.\r\n");
    }
}

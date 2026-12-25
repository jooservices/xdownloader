//! Translation of IDM command line switches into the existing `xdl` commands.

/// A switch or argument that this command line does not support.
#[derive(Debug, PartialEq, Eq)]
pub struct UnknownSwitch(pub String);

struct Download {
    url: String,
    folder: Option<String>,
    name: Option<String>,
    no_questions: bool,
    paused: bool,
    quit_when_done: bool,
}

impl Download {
    fn new(url: String) -> Self {
        Self {
            url,
            folder: None,
            name: None,
            no_questions: false,
            paused: false,
            quit_when_done: false,
        }
    }

    fn words(self) -> Vec<String> {
        let mut words = vec!["add".to_owned(), self.url];
        if let Some(folder) = self.folder {
            words.extend(["--to".to_owned(), folder]);
        }
        if let Some(name) = self.name {
            words.extend(["--name".to_owned(), name]);
        }
        if self.no_questions {
            words.push("--no-questions".to_owned());
        }
        if self.paused {
            words.push("--paused".to_owned());
        }
        if self.quit_when_done {
            words.extend(["--when-done".to_owned(), "quit".to_owned()]);
        }
        words
    }
}

fn value(args: &[String], at: &mut usize, switch: &str) -> Result<String, UnknownSwitch> {
    let Some(value) = args.get(*at + 1) else {
        return Err(UnknownSwitch(switch.to_owned()));
    };
    *at += 1;
    Ok(value.clone())
}

fn require_download<'a>(
    download: &'a mut Option<Download>,
    switch: &str,
) -> Result<&'a mut Download, UnknownSwitch> {
    download
        .as_mut()
        .ok_or_else(|| UnknownSwitch(switch.to_owned()))
}

fn finish(download: &mut Option<Download>, commands: &mut Vec<Vec<String>>) {
    if let Some(download) = download.take() {
        commands.push(download.words());
    }
}

/// Converts IDM switches to argument lists for the existing `xdl` parser.
///
/// A `/d` starts one download. Its `/p`, `/f`, `/n`, `/a`, and `/q` options apply to that
/// download. `/s` starts the main queue and may be used on its own.
pub fn translate(args: &[String]) -> Result<Vec<Vec<String>>, UnknownSwitch> {
    let mut commands = Vec::new();
    let mut download = None;
    let mut at = 0;
    while at < args.len() {
        let switch = args[at].to_ascii_lowercase();
        match switch.as_str() {
            "/d" => {
                finish(&mut download, &mut commands);
                download = Some(Download::new(value(args, &mut at, "/d")?));
            }
            "/p" => {
                let folder = value(args, &mut at, "/p")?;
                require_download(&mut download, "/p")?.folder = Some(folder);
            }
            "/f" => {
                let name = value(args, &mut at, "/f")?;
                require_download(&mut download, "/f")?.name = Some(name);
            }
            "/n" => require_download(&mut download, "/n")?.no_questions = true,
            "/a" => require_download(&mut download, "/a")?.paused = true,
            "/q" => require_download(&mut download, "/q")?.quit_when_done = true,
            "/s" => {
                finish(&mut download, &mut commands);
                commands.push(vec!["queue".to_owned(), "start".to_owned()]);
            }
            _ => return Err(UnknownSwitch(args[at].clone())),
        }
        at += 1;
    }
    finish(&mut download, &mut commands);
    Ok(commands)
}

#[cfg(test)]
mod tests {
    use super::{UnknownSwitch, translate};

    fn words(args: &[&str]) -> Vec<String> {
        args.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn test_ac1_every_switch_translates_in_lower_and_upper_case() {
        let expected = vec![words(&[
            "add",
            "url",
            "--to",
            "folder",
            "--name",
            "name.zip",
            "--no-questions",
            "--paused",
            "--when-done",
            "quit",
        ])];
        for switches in [
            words(&[
                "/d", "url", "/p", "folder", "/f", "name.zip", "/n", "/a", "/q",
            ]),
            words(&[
                "/D", "url", "/P", "folder", "/F", "name.zip", "/N", "/A", "/Q",
            ]),
        ] {
            assert_eq!(translate(&switches).unwrap(), expected);
        }
        assert_eq!(
            translate(&words(&["/S"])).unwrap(),
            vec![words(&["queue", "start"])]
        );
    }

    #[test]
    fn test_ac1_multiple_downloads_and_start_keep_their_order() {
        assert_eq!(
            translate(&words(&["/d", "one", "/a", "/d", "two", "/s"])).unwrap(),
            vec![
                words(&["add", "one", "--paused"]),
                words(&["add", "two"]),
                words(&["queue", "start"]),
            ]
        );
    }

    #[test]
    fn test_ac2_switches_that_need_a_download_are_named() {
        for (args, switch) in [
            (&["/p", "folder"][..], "/p"),
            (&["/f", "name.zip"], "/f"),
            (&["/n"], "/n"),
            (&["/a"], "/a"),
            (&["/q"], "/q"),
        ] {
            assert_eq!(
                translate(&words(args)),
                Err(UnknownSwitch(switch.to_owned()))
            );
        }
    }

    #[test]
    fn test_ac2_unknown_and_unsupported_switches_are_named() {
        for switch in ["/h", "/H", "/z"] {
            assert_eq!(
                translate(&words(&["/d", "url", switch])),
                Err(UnknownSwitch(switch.to_owned()))
            );
        }
        assert_eq!(translate(&[]).unwrap(), Vec::<Vec<String>>::new());
    }

    #[test]
    fn test_ac2_switches_that_need_values_name_the_missing_switch() {
        for args in [&["/d"][..], &["/d", "url", "/p"], &["/d", "url", "/f"]] {
            let switch = args.last().unwrap();
            assert_eq!(
                translate(&words(args)),
                Err(UnknownSwitch((*switch).to_owned()))
            );
        }
    }
}

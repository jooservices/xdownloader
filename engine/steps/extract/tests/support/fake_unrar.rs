//! Stands in for unrar in the tests. It is called like the real one: `x -y -o- -idq [-p-] <archive> <folder>/`,
//! and the password, when there is one, comes on the standard input.
//!
//! What it does is written in the archive itself, one directive per line. The parts of an archive in
//! several parts (`a.part1.rar`, `a.part2.rar`, ...) are read one after the other, so each part may
//! hold other directives.
//!   needs <password>      the password must come on stdin, `-p-` or no password is exit 11
//!   file <name> <text>    writes the file `name` with the text
//!   big <name> <bytes>    writes the file `name` with that many zero bytes
//!   link <name>           makes a link `name` to the folder above (only where links exist)
//!   damaged               exit 3
//!   exit <code>           exit with that code
//!   sleep                 waits a minute, for the tests of the time limit
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::exit;

fn part_name(first: &Path, number: u32) -> Option<PathBuf> {
    let name = first.file_name()?.to_str()?;
    let at = name.find(".part")? + ".part".len();
    let digits = name[at..].chars().take_while(char::is_ascii_digit).count();
    let width = if name[at..at + digits].starts_with('0') {
        digits
    } else {
        0
    };
    let rest = &name[at + digits..];
    Some(first.with_file_name(format!("{}{:0width$}{rest}", &name[..at], number)))
}

fn lines(first: &Path) -> Vec<String> {
    let mut all = Vec::new();
    let mut number = 1;
    let mut part = first.to_path_buf();
    while let Ok(text) = fs::read_to_string(&part) {
        all.extend(text.lines().map(str::to_owned));
        number += 1;
        match part_name(first, number) {
            Some(next) => part = next,
            None => break,
        }
    }
    all
}

fn write(folder: &Path, name: &str, bytes: &[u8]) {
    let path = folder.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

#[cfg(unix)]
fn link(folder: &Path, name: &str) {
    std::os::unix::fs::symlink("..", folder.join(name)).unwrap();
}
#[cfg(not(unix))]
fn link(folder: &Path, name: &str) {
    write(folder, name, b"link");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let archive = PathBuf::from(&args[args.len() - 2]);
    let folder = PathBuf::from(&args[args.len() - 1]);
    let mut asked = String::new();
    std::io::stdin().read_to_string(&mut asked).ok();
    let calls = archive.with_file_name("xd-fake-unrar.calls");
    let mut before = fs::read_to_string(&calls).unwrap_or_default();
    before.push_str(&format!("{}|stdin={}\n", args.join("\u{1f}"), asked.trim()));
    fs::write(&calls, before).unwrap();
    let password = args
        .iter()
        .all(|arg| arg != "-p-")
        .then(|| asked.trim().to_owned());
    for line in lines(&archive) {
        let (word, rest) = line.split_once(' ').unwrap_or((line.as_str(), ""));
        match word {
            "needs" if password.as_deref() != Some(rest) => exit(11),
            "file" => {
                let (name, text) = rest.split_once(' ').unwrap_or((rest, ""));
                write(&folder, name, text.as_bytes());
            }
            "big" => {
                let (name, bytes) = rest.split_once(' ').unwrap();
                write(&folder, name, &vec![0; bytes.parse().unwrap()]);
            }
            "link" => link(&folder, rest),
            "damaged" => exit(3),
            "exit" => exit(rest.parse().unwrap()),
            "sleep" => std::thread::sleep(std::time::Duration::from_secs(60)),
            _ => {}
        }
    }
}

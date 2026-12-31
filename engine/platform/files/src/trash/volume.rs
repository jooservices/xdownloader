//! Whether the disk that holds a file has a recycle bin.

use std::path::{Path, PathBuf};

pub(super) fn ready(path: &Path) -> bool {
    #[cfg(windows)]
    {
        dir_of(path).is_some()
    }
    #[cfg(not(windows))]
    {
        unix::ready(path)
    }
}

fn dir_of(path: &Path) -> Option<PathBuf> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())?;
    parent.is_dir().then(|| parent.to_path_buf())
}

#[cfg(not(windows))]
mod unix {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::dir_of;

    pub(super) fn ready(path: &Path) -> bool {
        dir_of(path).is_some_and(|folder| on_home(&folder) || foreign_on(&mount_of(&folder)))
    }

    fn on_home(folder: &Path) -> bool {
        on_home_anchor(folder, home_anchor().as_deref())
    }

    pub(super) fn on_home_anchor(folder: &Path, anchor: Option<&Path>) -> bool {
        let Some(anchor) = anchor else {
            return false;
        };
        let Some(anchor_dir) = nearest_dir(anchor) else {
            return false;
        };
        devices_match(folder, &anchor_dir)
    }

    fn home_anchor() -> Option<PathBuf> {
        anchor_from(
            env_path("XDG_DATA_HOME").as_deref(),
            env_path("HOME").as_deref(),
        )
    }

    pub(super) fn anchor_from(data_home: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
        if let Some(data) = data_home {
            return Some(data.to_path_buf());
        }
        home.map(|path| path.join(".local/share"))
    }

    fn env_path(key: &str) -> Option<PathBuf> {
        env_path_of(std::env::var_os(key))
    }

    pub(super) fn env_path_of(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
        let value = value?;
        (!value.is_empty()).then(|| PathBuf::from(value))
    }

    fn nearest_dir(path: &Path) -> Option<PathBuf> {
        if path.is_dir() {
            return Some(path.to_path_buf());
        }
        path.parent()
            .filter(|parent| parent.is_dir())
            .map(Path::to_path_buf)
    }

    fn devices_match(left: &Path, right: &Path) -> bool {
        device(left)
            .zip(device(right))
            .is_some_and(|(one, other)| one == other)
    }

    fn device(path: &Path) -> Option<u64> {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(path).ok().map(|meta| meta.dev())
    }

    fn foreign_on(mount: &Path) -> bool {
        writable_dir(mount) || sticky_for(mount, user_id())
    }

    pub(super) fn writable_dir(path: &Path) -> bool {
        fs::metadata(path).is_ok_and(|meta| meta.is_dir() && !meta.permissions().readonly())
    }

    pub(super) fn sticky_for(mount: &Path, uid: Option<u32>) -> bool {
        let Some(uid) = uid else {
            return false;
        };
        is_sticky_dir(&mount.join(".Trash").join(uid.to_string()))
    }

    fn user_id() -> Option<u32> {
        user_id_from(Path::new("/proc/self/status"))
    }

    /// The user in the status file of the system, or the user of this process on a system that
    /// has no such file.
    pub(super) fn user_id_from(status: &Path) -> Option<u32> {
        user_id_at(status).or_else(effective_user)
    }

    pub(super) fn effective_user() -> Option<u32> {
        Some(rustix::process::geteuid().as_raw())
    }

    pub(super) fn user_id_at(path: &Path) -> Option<u32> {
        let text = fs::read_to_string(path).ok()?;
        uid_line(&text)
    }

    pub(super) fn uid_line(text: &str) -> Option<u32> {
        let line = text.lines().find(|line| line.starts_with("Uid:"))?;
        line.split_whitespace().nth(1)?.parse().ok()
    }

    fn is_sticky_dir(path: &Path) -> bool {
        let Ok(meta) = fs::metadata(path) else {
            return false;
        };
        meta.is_dir() && mode_of(&meta) & 0o1000 != 0
    }

    fn mode_of(meta: &std::fs::Metadata) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode()
    }

    /// The mount point of the volume that holds `folder`, asked of the system.
    #[cfg(target_os = "macos")]
    fn mount_of(folder: &Path) -> PathBuf {
        mounted::of(&normalized(folder))
    }

    #[cfg(not(target_os = "macos"))]
    fn mount_of(folder: &Path) -> PathBuf {
        let folder = normalized(folder);
        let table = text_or_empty(fs::read_to_string("/proc/self/mountinfo"));
        longest_mount(&table, &folder)
    }

    pub(super) fn normalized(path: &Path) -> PathBuf {
        fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn text_or_empty(read: Result<String, std::io::Error>) -> String {
        read.unwrap_or_default()
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn longest_mount(table: &str, path: &Path) -> PathBuf {
        let mut best = PathBuf::from("/");
        for point in mount_points(table) {
            if path.starts_with(&point) && point.as_os_str().len() > best.as_os_str().len() {
                best = point;
            }
        }
        best
    }

    #[cfg(not(target_os = "macos"))]
    fn mount_points(table: &str) -> Vec<PathBuf> {
        table.lines().filter_map(mount_point).collect()
    }

    #[cfg(not(target_os = "macos"))]
    fn mount_point(line: &str) -> Option<PathBuf> {
        let raw = line.split_whitespace().nth(4)?;
        Some(PathBuf::from(raw.replace("\\040", " ")))
    }

    /// macOS has no `/proc`: the system itself says where the volume of a folder is mounted.
    #[cfg(target_os = "macos")]
    mod mounted {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        use std::path::{Path, PathBuf};

        pub(super) fn of(folder: &Path) -> PathBuf {
            rustix::fs::statfs(folder).map_or_else(
                |_| PathBuf::from("/"),
                |stat| PathBuf::from(OsStr::from_bytes(&name_bytes(&stat.f_mntonname))),
            )
        }

        fn name_bytes(raw: &[std::ffi::c_char]) -> Vec<u8> {
            raw.iter()
                .take_while(|byte| **byte != 0)
                .map(|byte| byte.cast_unsigned())
                .collect()
        }
    }

    #[cfg(test)]
    mod tests {
        use std::fs;
        use std::path::{Path, PathBuf};

        use super::{
            anchor_from, devices_match, effective_user, env_path_of, foreign_on, is_sticky_dir,
            nearest_dir, normalized, on_home_anchor, ready, sticky_for, uid_line, user_id,
            user_id_at, user_id_from, writable_dir,
        };

        #[test]
        fn a_writable_foreign_disk_is_ready_and_a_readonly_one_is_not() {
            let base = Some(PathBuf::from("/dev/shm"))
                .filter(|shm| shm.is_dir())
                .unwrap_or_else(std::env::temp_dir);
            let folder = base.join(format!("xd-volume-{}", std::process::id()));
            fs::create_dir_all(&folder).expect("shm");
            let file = folder.join("a.bin");
            fs::write(&file, b"x").expect("file");
            assert!(ready(&file));
            assert!(!ready(Path::new("/proc/self/status")));
            let _ = fs::remove_dir_all(&folder);
        }

        #[test]
        fn anchors_follow_the_data_home_then_the_home() {
            assert_eq!(
                anchor_from(Some(Path::new("/data")), None),
                Some(PathBuf::from("/data"))
            );
            assert_eq!(
                anchor_from(None, Some(Path::new("/home/u"))),
                Some(PathBuf::from("/home/u/.local/share"))
            );
            assert_eq!(anchor_from(None, None), None);
            assert_eq!(env_path_of(None), None);
            assert_eq!(env_path_of(Some(std::ffi::OsString::new())), None);
            assert_eq!(env_path_of(Some("a".into())), Some(PathBuf::from("a")));
        }

        /// A small disk image is attached outside `/Volumes`: only the system knows its mount.
        #[cfg(target_os = "macos")]
        #[test]
        fn a_mounted_disk_image_is_found_ac1() {
            let root = std::env::temp_dir().join(format!("xd-volume-ac1-{}", std::process::id()));
            let mount = root.join("mount");
            fs::create_dir_all(&mount).expect("folder");
            let image = root.join("disk.dmg");
            hdiutil(
                &["create", "-size", "8m", "-fs", "HFS+", "-volname", "xdac1"],
                &[&image],
            );
            let _detach = Detach(root.clone(), mount.clone());
            hdiutil(&["attach", "-nobrowse", "-mountpoint"], &[&mount, &image]);
            let file = mount.join("a.bin");
            fs::write(&file, b"x").expect("file");
            assert!(ready(&file));
        }

        #[cfg(target_os = "macos")]
        fn hdiutil(args: &[&str], paths: &[&Path]) {
            let mut command = std::process::Command::new("hdiutil");
            command.args(args).args(paths);
            assert!(command.status().expect("hdiutil").success());
        }

        /// Detaches the image and removes the folder when the test ends, also when it fails.
        #[cfg(target_os = "macos")]
        struct Detach(PathBuf, PathBuf);

        #[cfg(target_os = "macos")]
        impl Drop for Detach {
            fn drop(&mut self) {
                let _ = std::process::Command::new("hdiutil")
                    .args(["detach", "-force"])
                    .arg(&self.1)
                    .status();
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        #[test]
        fn a_uid_line_is_the_second_field() {
            assert_eq!(uid_line("Name: a\nUid:\t1000\t1000\n"), Some(1000));
            assert_eq!(uid_line("Name: a\n"), None);
            assert_eq!(uid_line("Uid: nope\n"), None);
            assert_eq!(uid_line("Uid:\n"), None);
            assert!(user_id().is_some());
            assert_eq!(user_id_from(Path::new("xd-no-status")), effective_user());
        }

        #[test]
        fn the_nearest_directory_and_the_same_disk_are_found() {
            let root = std::env::temp_dir().join(format!("xd-volume-near-{}", std::process::id()));
            fs::create_dir_all(&root).expect("folder");
            let file = root.join("a.bin");
            fs::write(&file, b"x").expect("file");
            let status = root.join("status");
            fs::write(&status, "Uid:\t7\t7\n").expect("status");
            assert_paths(&root, &file, &status);
            assert_disks(&root, &file);
            let _ = fs::remove_dir_all(&root);
        }

        fn assert_paths(root: &Path, file: &Path, status: &Path) {
            assert_eq!(user_id_at(status), Some(7));
            assert_eq!(user_id_at(Path::new("xd-no-status")), None);
            assert_eq!(nearest_dir(root), Some(root.to_path_buf()));
            assert_eq!(nearest_dir(file), Some(root.to_path_buf()));
            assert!(nearest_dir(Path::new("no/such/file")).is_none());
            assert!(!on_home_anchor(root, None));
            assert!(!on_home_anchor(root, Some(Path::new("no/such/anchor"))));
            assert!(on_home_anchor(root, Some(root)));
        }

        fn assert_disks(root: &Path, file: &Path) {
            assert!(!on_home_anchor(Path::new("/proc"), Some(root)));
            assert!(devices_match(root, file));
            assert!(!devices_match(root, Path::new("/proc")));
            assert!(!devices_match(Path::new("xd-missing-device"), root));
            assert_eq!(normalized(root), fs::canonicalize(root).expect("canon"));
            assert_eq!(normalized(&root.join("missing")), root.join("missing"));
        }

        #[cfg(not(target_os = "macos"))]
        #[test]
        fn the_longest_mount_point_wins() {
            use super::{longest_mount, text_or_empty};
            use std::io;

            assert_eq!(text_or_empty(Ok("a".into())), "a");
            assert_eq!(text_or_empty(Err(io::Error::other("x"))), "");
            let table = "\
short line
20 1 2 3 /dev/shm rw -
20 1 2 3 / rw -
20 1 2 3 /other rw -
20 1 2 3 /my\\040disk rw -
";
            assert_eq!(
                longest_mount(table, Path::new("/dev/shm/a")),
                PathBuf::from("/dev/shm")
            );
            assert_eq!(
                longest_mount(table, Path::new("/my disk/a")),
                PathBuf::from("/my disk")
            );
            assert_eq!(
                longest_mount("", Path::new("/dev/shm/a")),
                PathBuf::from("/")
            );
        }

        #[test]
        fn a_sticky_bin_counts_when_the_mount_itself_is_not_writable() {
            let root =
                std::env::temp_dir().join(format!("xd-volume-sticky-{}", std::process::id()));
            fs::create_dir_all(&root).expect("folder");
            let file = root.join("a.bin");
            fs::write(&file, b"x").expect("file");
            let uid = user_id().expect("uid");
            let trash = root.join(".Trash").join(uid.to_string());
            fs::create_dir_all(&trash).expect("trash");
            let _reset = Reset(&root);
            assert_open(&root, &file);
            set_mode(&root, 0o555);
            assert_closed(&root, &file, uid);
            set_mode(&trash, 0o1755);
            assert_stuck(&root, &trash, uid);
            set_mode(&trash, 0o755);
            assert_clear(&root, &trash);
            set_mode(&root, 0o755);
            set_mode(Path::new("xd-no-mode"), 0o755);
            let _ = fs::remove_dir_all(&root);
        }

        fn assert_open(root: &Path, file: &Path) {
            assert!(writable_dir(root));
            assert!(foreign_on(root));
            assert!(!is_sticky_dir(file));
            assert!(!is_sticky_dir(Path::new("xd-no-sticky")));
        }

        fn assert_closed(root: &Path, file: &Path, uid: u32) {
            assert!(!writable_dir(root));
            assert!(!writable_dir(file));
            assert!(!writable_dir(Path::new("xd-no-writable")));
            assert!(!foreign_on(root));
            assert!(!sticky_for(root, Some(uid.wrapping_add(1))));
        }

        fn assert_stuck(root: &Path, trash: &Path, uid: u32) {
            assert!(sticky_for(root, Some(uid)));
            assert!(!sticky_for(root, None));
            assert!(is_sticky_dir(trash));
            assert!(foreign_on(root));
        }

        fn assert_clear(root: &Path, trash: &Path) {
            assert!(!is_sticky_dir(trash));
            assert!(!foreign_on(root));
        }

        struct Reset<'a>(&'a Path);

        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                set_mode(self.0, 0o755);
            }
        }

        fn set_mode(path: &Path, mode: u32) {
            use std::os::unix::fs::PermissionsExt;
            let Ok(meta) = fs::metadata(path) else {
                return;
            };
            let mut perms = meta.permissions();
            perms.set_mode(mode);
            let _ = fs::set_permissions(path, perms);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::ready;

    #[test]
    fn a_file_on_this_disk_has_a_bin_and_a_missing_folder_does_not() {
        let folder = std::env::temp_dir().join(format!("xd-volume-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("folder");
        let file = folder.join("a.bin");
        fs::write(&file, b"x").expect("file");
        assert!(ready(&file));
        assert!(!ready(root_path()));
        assert!(!ready(Path::new("a.bin")));
        assert!(!ready(Path::new("xd-no-such-volume/a.bin")));
        assert!(!ready(&file.join("child")));
        let _ = fs::remove_dir_all(&folder);
    }

    #[cfg(windows)]
    fn root_path() -> &'static Path {
        Path::new(r"C:\")
    }

    #[cfg(not(windows))]
    fn root_path() -> &'static Path {
        Path::new("/")
    }
}

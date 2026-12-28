use std::{
    process::{Child, Command},
    sync::atomic::{AtomicU32, Ordering},
};

use super::*;

const WRITER_DIR: &str = "SEATIFY_TEST_STORE_WRITER_DIR";
const VALUE_LENGTH: usize = 200_000;

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("seatify-store-{}-{count}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn store(&self, product_id: &str) -> FileStore {
        FileStore::new(Some(self.0.clone()), product_id)
    }

    fn file_count(&self) -> usize {
        fs::read_dir(&self.0).unwrap().count()
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_store_without_a_file_is_empty() {
    let dir = TestDir::new();
    let store = FileStore::new(Some(dir.0.join("missing")), "prod_1");

    assert_eq!(store.load().unwrap(), None);
    store.delete().unwrap();
}

#[test]
fn a_save_replaces_the_value_and_a_delete_removes_it() {
    let dir = TestDir::new();
    let store = dir.store("prod_1");
    let other = dir.store("prod_2");
    store.save(b"first, which is longer").unwrap();
    store.save(b"second").unwrap();
    other.save(b"other").unwrap();

    assert_eq!(store.load().unwrap().unwrap(), b"second");
    assert_eq!(dir.file_count(), 2);

    store.delete().unwrap();
    assert_eq!(store.load().unwrap(), None);
    assert_eq!(other.load().unwrap().unwrap(), b"other");
}

#[cfg(unix)]
#[test]
fn only_the_user_can_read_the_file() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TestDir::new();
    let store = FileStore::new(Some(dir.0.join("seatify")), "prod_1");
    store.save(b"value").unwrap();

    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&store.dir().unwrap()), 0o700);
    assert_eq!(mode(&store.path().unwrap()), 0o600);
}

#[test]
fn the_file_stays_in_its_folder() {
    let store = FileStore::new(Some("folder".into()), "../../other");

    let path = store.path().unwrap();
    assert_eq!(path.parent().unwrap(), Path::new("folder"));
    assert_eq!(path.file_name().unwrap(), "license...%2F..%2Fother.json");
}

#[test]
fn a_save_that_fails_keeps_the_value_and_leaves_no_other_file() {
    let dir = TestDir::new();
    let store = dir.store("prod_1");
    // A file cannot replace a folder, so the last step of the save fails.
    fs::create_dir_all(store.path().unwrap().join("child")).unwrap();

    store.save(b"value").unwrap_err();

    assert_eq!(dir.file_count(), 1);
}

type Folder = (
    &'static [(&'static str, &'static str)],
    Option<&'static str>,
);

#[test]
fn the_default_folder_comes_from_the_environment() {
    #[cfg(windows)]
    const FOLDERS: &[Folder] = &[
        (&[("LocalAppData", r"C:\data")], Some(r"C:\data")),
        (&[("LocalAppData", "")], None),
        (&[], None),
    ];
    #[cfg(target_os = "macos")]
    const FOLDERS: &[Folder] = &[
        (
            &[("HOME", "/home/anna"), ("XDG_CONFIG_HOME", "/config")],
            Some("/home/anna/Library/Application Support"),
        ),
        (&[("HOME", "")], None),
        (&[], None),
    ];
    #[cfg(not(any(windows, target_os = "macos")))]
    const FOLDERS: &[Folder] = &[
        (&[("HOME", "/home/anna")], Some("/home/anna/.config")),
        (
            &[("HOME", "/home/anna"), ("XDG_CONFIG_HOME", "/config")],
            Some("/config"),
        ),
        (
            &[("HOME", "/home/anna"), ("XDG_CONFIG_HOME", "config")],
            None,
        ),
        (&[], None),
    ];

    for (environment, expected) in FOLDERS {
        let dir = user_store_dir(|name| {
            let (_, value) = environment.iter().find(|(key, _)| *key == name)?;
            Some(value.into())
        });

        assert_eq!(
            dir.ok().as_deref(),
            expected.map(Path::new),
            "{environment:?}"
        );
    }
}

// This is the program of the next two tests. It saves long values until the test ends it.
#[test]
fn store_writer_process() {
    let Some(dir) = env::var_os(WRITER_DIR) else {
        return;
    };

    let store = FileStore::new(Some(dir.into()), "prod_1");
    for letter in (b'a'..=b'z').cycle() {
        store.save(&vec![letter; VALUE_LENGTH]).unwrap();
    }
}

struct Writer(Child);

impl Writer {
    fn start(dir: &TestDir) -> Self {
        let program = env::current_exe().unwrap();
        let child = Command::new(program)
            .args(["--exact", "file_store::tests::store_writer_process"])
            .env(WRITER_DIR, &dir.0)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        Self(child)
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn has_whole_value(store: &FileStore) -> bool {
    let Some(value) = store.load().unwrap() else {
        return false;
    };
    assert_eq!(value.len(), VALUE_LENGTH);
    assert!(value.iter().all(|letter| *letter == value[0]));

    true
}

fn wait_for_value(store: &FileStore) {
    let started = Instant::now();
    while !has_whole_value(store) {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "The other program saved no value."
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_crash_during_a_write_keeps_a_whole_value() {
    for run in 0..10 {
        let dir = TestDir::new();
        let store = dir.store("prod_1");
        let writer = Writer::start(&dir);
        wait_for_value(&store);

        thread::sleep(Duration::from_millis(run * 3));
        drop(writer);

        assert!(has_whole_value(&store), "The value is gone.");
        store.save(b"after the crash").unwrap();
    }
}

#[test]
fn two_programs_do_not_damage_the_file_of_each_other() {
    let dir = TestDir::new();
    let store = dir.store("prod_1");
    let _writers = [Writer::start(&dir), Writer::start(&dir)];
    wait_for_value(&store);

    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(1) {
        assert!(has_whole_value(&store), "The value is gone.");
    }
    for _ in 0..50 {
        store.save(&vec![b'z'; VALUE_LENGTH]).unwrap();
    }
}

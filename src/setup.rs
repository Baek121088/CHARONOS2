//! Puts the program on a computer and takes it away again.
//!
//! The setup is the program itself with a package behind its end. Started like that, it shows the
//! setup instead, and copies the part before the package to where it is to be installed.

mod window;

pub use window::{install, uninstall};

use crate::{
    lang::{say, tr},
    media, project, system,
    update::{self, sha256_of},
    ytdlp::TOOL,
};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::Duration,
};

/// Its bytes are turned around in here, so that they are only found behind the package.
const MARK: [u8; 8] = *b"1PUTESHC";
/// A signature may follow the mark.
const REACH: u64 = 64 << 10;
const PROGRAM: &str = "CHARONOS.exe";
const NOTICES: [&str; 2] = ["THIRD-PARTY-NOTICES.txt", "yt-dlp-LICENSE.txt"];
const SHORTCUT: &str = "CHARONOS.lnk";
const PROJECT_TYPE: &str = "CHARONOS.Project";
const VIDEO_TYPE: &str = "CHARONOS.Video";
pub const UNINSTALL: &str = "--uninstall";

/// Where the package begins and ends in a setup.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Package {
    start: u64,
    end: u64,
    sha256: [u8; 32],
}

impl Package {
    pub fn find(program: &Path) -> Option<Self> {
        let mut file = File::open(program).ok()?;
        let length = file.metadata().ok()?.len();
        let from = length.saturating_sub(REACH);
        file.seek(SeekFrom::Start(from)).ok()?;
        let mut tail = Vec::new();
        file.read_to_end(&mut tail).ok()?;
        let mut mark = MARK;
        mark.reverse();
        let at = tail.windows(mark.len()).rposition(|part| part == mark)?;
        let head = at.checked_sub(40)?;
        let end = from + head as u64;
        let size = u64::from_le_bytes(tail[head + 32..at].try_into().ok()?);
        let start = end.checked_sub(size).filter(|start| *start > 0)?;
        let sha256 = tail[head..head + 32].try_into().ok()?;
        Some(Self { start, end, sha256 })
    }

    /// The program and the files that come along with it.
    fn open(self, setup: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
        let damaged = || tr("설치 파일이 손상되었습니다. 다시 내려받으세요.").to_owned();
        let mut whole = Vec::new();
        let file = File::open(setup).map_err(|error| error.to_string())?;
        file.take(self.end)
            .read_to_end(&mut whole)
            .map_err(|error| error.to_string())?;
        let sum: String = self
            .sha256
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if sha256_of(&whole) != sum {
            return Err(damaged());
        }
        let mut files = update::unzip(&whole[self.start as usize..]).ok_or_else(damaged)?;
        files.retain(|(name, _)| name == TOOL || NOTICES.contains(&name.as_str()));
        whole.truncate(self.start as usize);
        files.push((PROGRAM.into(), whole));
        Ok(files)
    }
}

/// The places outside of the program's folder. Tests have their own.
#[derive(Clone, Debug)]
struct Places {
    desktop: Option<PathBuf>,
    menu: Option<PathBuf>,
    /// Goes before the name of every key.
    keys: String,
}

impl Places {
    fn of_user() -> Self {
        Self {
            desktop: system::known_folder(system::Known::Desktop),
            menu: system::known_folder(system::Known::Programs),
            keys: r"Software\".into(),
        }
    }

    fn entry(&self) -> String {
        format!(
            r"{}Microsoft\Windows\CurrentVersion\Uninstall\CHARONOS",
            self.keys
        )
    }

    fn registered_apps(&self) -> String {
        format!(r"{}RegisteredApplications", self.keys)
    }

    fn capabilities(&self) -> String {
        format!(r"{}CHARONOS\Capabilities", self.keys)
    }

    fn class(&self, name: &str) -> String {
        format!(r"{}Classes\{name}", self.keys)
    }

    fn has_link(&self, folder: &Option<PathBuf>) -> bool {
        folder
            .as_ref()
            .is_some_and(|folder| folder.join(SHORTCUT).exists())
    }

    fn has_type(&self, name: &str) -> bool {
        system::text(&self.class(name), "").is_some()
    }

    /// Where it is installed already.
    fn installed(&self) -> Option<PathBuf> {
        let folder = system::text(&self.entry(), "InstallLocation")?;
        Some(PathBuf::from(folder)).filter(|folder| folder.is_absolute())
    }
}

/// The folder of the user's own programs. Everyone may write there without being administrator,
/// which updates need too.
fn usual_folder() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(local.join("Programs").join(update::NAME))
}

/// The files get a folder of their own, so that nothing else is in it when it is removed.
fn own_folder(chosen: PathBuf) -> PathBuf {
    let named = chosen
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(update::NAME));
    if named {
        chosen
    } else {
        chosen.join(update::NAME)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Choices {
    folder: PathBuf,
    desktop: bool,
    menu: bool,
    /// Open project files with a double click.
    projects: bool,
    /// Be among the programs that open videos.
    videos: bool,
}

/// Put a file in the place of another one, which may be a program that is running.
fn put(file: &Path, data: &[u8]) -> io::Result<()> {
    let mut new = file.as_os_str().to_owned();
    new.push(".new");
    let (new, old) = (PathBuf::from(new), file.with_extension("old"));
    fs::write(&new, data)?;
    let mut moved = fs::rename(&new, file);
    if moved.is_err() && file.exists() {
        let _ = fs::remove_file(&old);
        moved = fs::rename(file, &old).and_then(|()| {
            fs::rename(&new, file).inspect_err(|_| {
                let _ = fs::rename(&old, file);
            })
        });
    }
    moved.inspect_err(|_| {
        let _ = fs::remove_file(&new);
    })
}

/// Install everything. Tells how far it has come, up to 1. Returns the program.
fn set_up(
    files: &[(String, Vec<u8>)],
    choices: &Choices,
    places: &Places,
    tell: impl Fn(f32, &'static str),
) -> Result<PathBuf, String> {
    let folder = &choices.folder;
    let denied = |error: io::Error| {
        say(
            "이 폴더에 설치할 수 없습니다. 다른 폴더를 고르세요. ({})",
            &[&error],
        )
    };
    fs::create_dir_all(folder).map_err(denied)?;
    let total: usize = files.iter().map(|(_, data)| data.len()).sum();
    let mut done = 0;
    for (name, data) in files {
        tell(
            0.9 * done as f32 / total.max(1) as f32,
            "파일을 복사하는 중…",
        );
        let file = folder.join(name);
        // The downloader that is there may be a newer one, as it updates itself.
        if name != TOOL || !file.exists() {
            put(&file, data).map_err(denied)?;
        }
        done += data.len();
    }
    tell(0.92, "Windows에 등록하는 중…");
    let program = folder.join(PROGRAM);
    let before = places.installed();
    if before.is_some() {
        // What was chosen the last time but not this time goes.
        unregister(places);
    }
    register(&program, choices, places, total).map_err(|error| {
        say(
            "프로그램은 복사했지만 Windows에 등록하지 못했습니다. {}",
            &[&error],
        )
    })?;
    // One that was in another folder isn't in the list of Windows any more. If it is running, it
    // stays as it is.
    let same = |other: &Path| fs::canonicalize(other).ok() == fs::canonicalize(folder).ok();
    if let Some(before) = before.filter(|before| !same(before))
        && fs::remove_file(before.join(PROGRAM)).is_ok()
    {
        remove_rest(&before);
    }
    tell(1.0, "설치를 마쳤습니다");
    Ok(program)
}

fn register(program: &Path, choices: &Choices, places: &Places, size: usize) -> io::Result<()> {
    let links = [
        (&places.desktop, choices.desktop),
        (&places.menu, choices.menu),
    ];
    for (folder, wanted) in links {
        let Some(link) = folder.as_ref().map(|folder| folder.join(SHORTCUT)) else {
            continue;
        };
        if wanted {
            system::shortcut(&link, program)?;
        }
    }
    let quoted = format!("\"{}\"", program.display());
    let open = format!("{quoted} \"%1\"");
    let icon = format!("{quoted},0");
    let kinds = [
        (PROJECT_TYPE, tr("CHARONOS 프로젝트"), choices.projects),
        (VIDEO_TYPE, tr("동영상"), choices.videos),
    ];
    for (kind, title, wanted) in kinds {
        if !wanted {
            continue;
        }
        let class = places.class(kind);
        system::set_text(&class, "", title)?;
        system::set_text(&format!(r"{class}\DefaultIcon"), "", &icon)?;
        system::set_text(
            &format!(r"{class}\shell\open"),
            "FriendlyAppName",
            update::NAME,
        )?;
        system::set_text(&format!(r"{class}\shell\open\command"), "", &open)?;
    }
    if choices.projects {
        let ending = places.class(&format!(".{}", project::EXTENSION));
        let before = system::text(&ending, "").filter(|before| before != PROJECT_TYPE);
        if let Some(before) = before {
            system::set_text(&places.class(PROJECT_TYPE), "Before", &before)?;
        }
        system::set_text(&ending, "", PROJECT_TYPE)?;
    }
    if choices.videos {
        let caps = places.capabilities();
        system::set_text(&caps, "ApplicationName", update::NAME)?;
        system::set_text(&caps, "ApplicationDescription", tr("동영상 재생 및 분석"))?;
        system::set_text(&caps, "ApplicationIcon", &icon)?;
        let formats = format!(r"{caps}\FileAssociations");
        for ending in media::video_extensions() {
            let list = places.class(&format!(r".{ending}\OpenWithProgids"));
            system::set_text(&list, VIDEO_TYPE, "")?;
            system::set_text(&formats, &format!(".{ending}"), VIDEO_TYPE)?;
        }
        system::set_text(&places.registered_apps(), update::NAME, &caps)?;
    }
    let entry = places.entry();
    let folder = choices.folder.to_string_lossy();
    let remove = format!("{quoted} {UNINSTALL}");
    for (name, text) in [
        ("DisplayName", update::NAME),
        ("DisplayVersion", update::VERSION),
        ("Publisher", update::NAME),
        ("DisplayIcon", &icon),
        ("InstallLocation", &folder),
        ("UninstallString", &remove),
    ] {
        system::set_text(&entry, name, text)?;
    }
    for (name, number) in [
        ("EstimatedSize", (size >> 10) as u32),
        ("NoModify", 1),
        ("NoRepair", 1),
    ] {
        system::set_number(&entry, name, number)?;
    }
    system::files_changed();
    Ok(())
}

/// Updates replace the program without the setup, so the list of Windows learns the new version.
pub fn note_version() {
    let places = Places::of_user();
    let here = std::env::current_exe().ok();
    let Some(folder) = here.as_deref().and_then(Path::parent) else {
        return;
    };
    let entry = places.entry();
    if places.installed().as_deref() == Some(folder)
        && system::text(&entry, "DisplayVersion").as_deref() != Some(update::VERSION)
    {
        let _ = system::set_text(&entry, "DisplayVersion", update::VERSION);
    }
}

/// Everything that came along with the program, and its folder unless the user has something in it.
fn remove_rest(folder: &Path) {
    let rest = NOTICES
        .into_iter()
        .chain([TOOL, "CHARONOS.old", "CHARONOS.new"]);
    for name in rest {
        let _ = fs::remove_file(folder.join(name));
    }
    let _ = fs::remove_dir(folder);
}

/// Take back all that `register` did.
fn unregister(places: &Places) {
    for link in [&places.desktop, &places.menu].into_iter().flatten() {
        let _ = fs::remove_file(link.join(SHORTCUT));
    }
    let ending = places.class(&format!(".{}", project::EXTENSION));
    if system::text(&ending, "").as_deref() == Some(PROJECT_TYPE) {
        match system::text(&places.class(PROJECT_TYPE), "Before") {
            Some(before) => {
                let _ = system::set_text(&ending, "", &before);
            }
            None => system::remove_value(&ending, ""),
        }
    }
    for ending in media::video_extensions() {
        let list = places.class(&format!(r".{ending}\OpenWithProgids"));
        system::remove_value(&list, VIDEO_TYPE);
    }
    let apps = places.registered_apps();
    let caps = places.capabilities();
    if system::text(&apps, update::NAME).as_ref() == Some(&caps) {
        system::remove_value(&apps, update::NAME);
    }
    for key in [
        caps,
        places.class(PROJECT_TYPE),
        places.class(VIDEO_TYPE),
        places.entry(),
    ] {
        system::remove_key(&key);
    }
}

/// Remove what the setup made, and nothing else. `settings` is the folder with the preferences if
/// they are to go too.
fn take_away(folder: &Path, settings: Option<&Path>, places: &Places) -> Result<(), String> {
    let program = folder.join(PROGRAM);
    // The program that asked for this may still be closing.
    let mut tries = 0;
    while let Err(error) = fs::remove_file(&program) {
        if error.kind() == io::ErrorKind::NotFound {
            break;
        }
        tries += 1;
        if tries == 25 {
            return Err(tr("CHARONOS가 실행 중입니다. 닫은 뒤 다시 시도하세요.").into());
        }
        std::thread::sleep(Duration::from_millis(if cfg!(test) { 2 } else { 200 }));
    }
    remove_rest(folder);
    unregister(places);
    system::files_changed();

    if let Some(settings) = settings {
        const FILES: [&str; 7] = [
            "interface-motion",
            "settings.json",
            "always-on-top",
            "download-folder",
            "recent-projects.json",
            "saved-colors",
            "update-later",
        ];
        for name in FILES {
            let _ = fs::remove_file(settings.join(name));
        }
        let _ = fs::remove_dir_all(settings.join("recent-pictures"));
        let _ = fs::remove_dir(settings);
    }
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::project::new_id;
    use std::cell::RefCell;

    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let (mut body, mut list) = (Vec::new(), Vec::new());
        for (name, data) in files {
            let sizes = [data.len() as u32, data.len() as u32].map(u32::to_le_bytes);
            let start = body.len() as u32;
            body.extend(0x0403_4b50_u32.to_le_bytes());
            body.extend([0; 14]);
            body.extend(sizes.as_flattened());
            body.extend((name.len() as u16).to_le_bytes());
            body.extend([0; 2]);
            body.extend(name.as_bytes());
            body.extend(*data);
            list.extend(0x0201_4b50_u32.to_le_bytes());
            list.extend([0; 16]);
            list.extend(sizes.as_flattened());
            list.extend((name.len() as u16).to_le_bytes());
            list.extend([0; 12]);
            list.extend(start.to_le_bytes());
            list.extend(name.as_bytes());
        }
        let start = body.len() as u32;
        body.extend(&list);
        body.extend(0x0605_4b50_u32.to_le_bytes());
        body.extend([0; 6]);
        body.extend((files.len() as u16).to_le_bytes());
        body.extend((list.len() as u32).to_le_bytes());
        body.extend(start.to_le_bytes());
        body.extend([0; 2]);
        body
    }

    fn setup(program: &[u8]) -> Vec<u8> {
        use sha2::{Digest, Sha256};
        let zip = zip(&[
            (TOOL, b"MZ tool"),
            (NOTICES[0], b"notices"),
            (NOTICES[1], b"licence"),
            ("extra.dll", b"not ours"),
        ]);
        let mut whole = [program, &zip].concat();
        let sum = Sha256::digest(&whole);
        whole.extend(sum);
        whole.extend((zip.len() as u64).to_le_bytes());
        whole.extend(MARK.iter().rev());
        whole
    }

    #[test]
    fn the_setup_installs_updates_and_removes_only_its_own_things() {
        let root = std::env::temp_dir().join(new_id("charonos 설치 简体 日本-"));
        let id = new_id("charonos-test-");
        let places = Places {
            desktop: Some(root.join("바탕 화면")),
            menu: Some(root.join("menu")),
            keys: format!(r"Software\{id}\"),
        };
        fs::create_dir_all(places.desktop.as_ref().unwrap()).unwrap();
        let file = root.join("setup.exe");
        fs::write(&file, setup(b"MZ program one")).unwrap();
        let package = Package::find(&file).expect("a package");
        let files = package.open(&file).unwrap();
        assert_eq!(files.len(), 4);

        let before = r"Other.Project";
        let ending = places.class(&format!(".{}", project::EXTENSION));
        system::set_text(&ending, "", before).unwrap();
        let choices = Choices {
            folder: own_folder(root.join("새 폴더")),
            desktop: true,
            menu: true,
            projects: true,
            videos: true,
        };
        let parts = RefCell::new(Vec::new());
        let tell = |part, _| parts.borrow_mut().push(part);
        let program = set_up(&files, &choices, &places, tell).unwrap();
        assert!(parts.borrow().is_sorted());
        assert_eq!(fs::read(&program).unwrap(), b"MZ program one");
        assert!(program.with_file_name(TOOL).is_file());
        assert!(!program.with_file_name("extra.dll").exists());
        let link = places.desktop.as_ref().unwrap().join(SHORTCUT);
        assert!(fs::read(&link).unwrap().starts_with(&[0x4c, 0, 0, 0]));
        assert_eq!(places.installed().as_ref(), Some(&choices.folder));
        assert_eq!(system::text(&ending, "").as_deref(), Some(PROJECT_TYPE));
        let apps = places.registered_apps();
        let caps = places.capabilities();
        assert_eq!(system::text(&apps, update::NAME).as_ref(), Some(&caps));
        let formats = format!(r"{caps}\FileAssociations");
        for ext in media::video_extensions() {
            assert_eq!(
                system::text(&formats, &format!(".{ext}")).as_deref(),
                Some(VIDEO_TYPE)
            );
        }
        let command = places.class(&format!(r"{PROJECT_TYPE}\shell\open\command"));
        let command = system::text(&command, "").unwrap();
        assert_eq!(command, format!("\"{}\" \"%1\"", program.display()));

        // A newer one over it keeps the downloader, which may have updated itself.
        fs::write(program.with_file_name(TOOL), b"MZ newer").unwrap();
        fs::write(&file, setup(b"MZ program two")).unwrap();
        let files = Package::find(&file).unwrap().open(&file).unwrap();
        set_up(&files, &choices, &places, |_, _| {}).unwrap();
        assert_eq!(fs::read(&program).unwrap(), b"MZ program two");
        assert_eq!(fs::read(program.with_file_name(TOOL)).unwrap(), b"MZ newer");

        // Moved to another folder, with less than before.
        let choices = Choices {
            folder: own_folder(root.join("another")),
            desktop: false,
            projects: false,
            ..choices
        };
        let old = program;
        let program = set_up(&files, &choices, &places, |_, _| {}).unwrap();
        assert!(program.is_file() && !old.parent().unwrap().exists());
        assert!(!link.exists());
        assert!(places.menu.as_ref().unwrap().join(SHORTCUT).is_file());
        assert_eq!(system::text(&ending, "").as_deref(), Some(before));
        assert_eq!(places.installed().as_ref(), Some(&choices.folder));

        let own = choices.folder.join("my notes.txt");
        fs::write(&own, "mine").unwrap();
        take_away(&choices.folder, None, &places).unwrap();
        assert!(!program.exists() && !link.exists());
        assert_eq!(fs::read(&own).unwrap(), b"mine");
        assert_eq!(system::text(&ending, "").as_deref(), Some(before));
        assert!(places.installed().is_none());
        assert!(system::text(&apps, update::NAME).is_none());
        assert!(system::text(&formats, ".mp4").is_none());
        system::remove_key(&format!(r"Software\{id}"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_damaged_setup_installs_nothing_and_a_program_is_no_setup() {
        let root = std::env::temp_dir().join(new_id("charonos-setup-"));
        fs::create_dir_all(&root).unwrap();
        let file = root.join("setup.exe");
        let mut whole = setup(b"MZ program");
        // A signature behind the package does no harm.
        whole.extend([7; 900]);
        fs::write(&file, &whole).unwrap();
        assert!(Package::find(&file).unwrap().open(&file).is_ok());
        whole[4] ^= 1;
        fs::write(&file, &whole).unwrap();
        assert!(Package::find(&file).unwrap().open(&file).is_err());
        fs::write(&file, b"MZ program").unwrap();
        assert_eq!(Package::find(&file), None);
        // The mark in the program itself is turned around.
        assert_eq!(Package::find(&std::env::current_exe().unwrap()), None);
        fs::remove_dir_all(root).unwrap();
    }
}

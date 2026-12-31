//! Asks yt-dlp about a video link and lets it download the video.
use crate::lang::{say, tr};
use crate::{media::ContainerReader, net, update::sha256_of};
use eframe::egui::{ColorImage, Context};
use filmcraft_isobmff as mp4;
use filmcraft_media::{ByteReader, reader::FileReader};
use serde_json::Value;
use std::{
    ffi::OsString,
    fs::File,
    io::{BufRead, BufReader, BufWriter, Cursor, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    time::Duration,
};

const PROGRESS: &str = "CHARONOS_PROGRESS:";
const PARTS: &str = "CHARONOS_PARTS:";
const FILE: &str = "CHARONOS_FILE:";
/// The description of one video takes about a megabyte.
const LINE_LIMIT: u64 = 64 << 20;
const PICTURE_LIMIT: usize = 12 << 20;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Kind {
    #[default]
    Both,
    Video,
    Audio,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub title: String,
    /// Who made it, and how long it is.
    pub by: String,
    pub length: String,
    pub details: String,
    /// The heights the video comes in, the largest first.
    pub heights: Vec<u32>,
    picture: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Order {
    pub link: String,
    pub kind: Kind,
    /// 0 is the best there is.
    pub height: u32,
    pub cookies: Option<PathBuf>,
    pub folder: PathBuf,
}

#[derive(Debug, PartialEq)]
pub enum Stage {
    /// The part of the whole, and how fast it goes.
    Loading(f32, String),
    Joining,
}

pub enum News {
    Info(Result<Info, String>),
    Picture(ColorImage),
    Stage(Stage),
    Log(String),
    Done(Result<PathBuf, String>),
}

/// Work in the background. It ends when this is dropped.
pub struct Task {
    news: mpsc::Receiver<News>,
    stop: Arc<Stop>,
}

impl Task {
    fn start(ctx: &Context, work: impl FnOnce(&Stop, &dyn Fn(News)) + Send + 'static) -> Self {
        let (send, news) = mpsc::channel();
        let stop = Arc::new(Stop::default());
        let (ctx, stopped) = (ctx.clone(), stop.clone());
        std::thread::spawn(move || {
            work(&stopped, &|news| {
                let _ = send.send(news);
                ctx.request_repaint();
            });
        });
        Self { news, stop }
    }

    #[cfg(test)]
    pub fn pretend() -> (mpsc::Sender<News>, Self) {
        let (send, news) = mpsc::channel();
        let stop = Arc::default();
        (send, Self { news, stop })
    }

    pub fn next(&self) -> Option<News> {
        self.news.try_recv().ok()
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

pub fn look_up(link: String, cookies: Option<PathBuf>, ctx: &Context) -> Task {
    Task::start(ctx, move |stop, tell| {
        let info = describe(&link, cookies.as_deref(), stop);
        let picture = info.as_ref().ok().and_then(|info| info.picture.clone());
        tell(News::Info(info));
        if let Some(picture) = picture.and_then(|link| fetch_picture(&link)) {
            tell(News::Picture(picture));
        }
    })
}

pub fn download(order: Order, ctx: &Context) -> Task {
    Task::start(ctx, move |stop, tell| {
        tell(News::Done(fetch(&order, stop, tell)));
    })
}

// ---- Links ----

/// The host and the port of a link to a video.
fn address(link: &str) -> Option<(&str, u16)> {
    let link = link.trim();
    if link.contains(|c: char| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let (scheme, rest) = link.split_once("://")?;
    let port = match scheme.to_ascii_lowercase().as_str() {
        "https" => 443,
        "http" => 80,
        _ => return None,
    };
    let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let server = &rest[..end];
    if server.contains('@') {
        return None;
    }
    let (host, port) = match server.rsplit_once(':') {
        Some((host, number)) if !number.contains(']') => (host, number.parse().ok()?),
        _ => (server, port),
    };
    (!host.is_empty()).then_some((host, port))
}

pub fn is_link(text: &str) -> bool {
    address(text).is_some()
}

/// Nothing in the network at home may be asked, whoever made the link.
fn is_public(address: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match address {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(matches!(a, 0 | 10 | 127 | 224..)
                || a == 100 && (64..128).contains(&b)
                || a == 169 && b == 254
                || a == 172 && (16..32).contains(&b)
                || a == 192 && (b == 168 || b == 0 && matches!(c, 0 | 2))
                || (a, b, c) == (198, 51, 100)
                || (a, b, c) == (203, 0, 113))
        }
        IpAddr::V6(ip) => match (ip.to_ipv4_mapped(), ip.segments()) {
            (Some(ip), _) => is_public(IpAddr::V4(ip)),
            // Only 2000::/3 is in use for the internet, without the examples in it.
            (_, [first, second, ..]) => {
                first & 0xe000 == 0x2000 && (first, second) != (0x2001, 0xdb8)
            }
        },
    }
}

/// Look the server up: every address it has must be a public one.
fn check_link(link: &str) -> Result<(), String> {
    let (host, port) = address(link).ok_or(tr("올바른 http 또는 https 영상 링크를 입력하세요"))?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let found = std::net::ToSocketAddrs::to_socket_addrs(&(host, port))
        .map_err(|_| tr("링크의 서버를 찾을 수 없습니다. 인터넷 연결과 주소를 확인하세요"))?;
    let mut found = found.map(|address| address.ip()).peekable();
    if found.peek().is_none() || !found.all(is_public) {
        return Err(tr("이 주소에서는 다운로드할 수 없습니다").into());
    }
    Ok(())
}

// ---- Programs ----

/// Comes along with this program, next to it.
pub const TOOL: &str = "yt-dlp.exe";

/// A program next to this one, or one that is installed.
fn find_program(name: &str) -> Option<PathBuf> {
    let here = std::env::current_exe().ok();
    let here = here.as_deref().and_then(Path::parent).map(Path::to_owned);
    let path = std::env::var_os("PATH").unwrap_or_default();
    here.into_iter()
        .chain(std::env::split_paths(&path))
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(name))
        .find(|file| file.is_file())
}

fn downloader() -> Result<PathBuf, String> {
    find_program(TOOL).ok_or_else(|| {
        tr("yt-dlp.exe가 없습니다. 프로그램과 같은 폴더에 yt-dlp.exe를 넣고 다시 시도하세요").into()
    })
}

/// A folder of its own for each run, because a stopped program leaves its files behind.
struct Scratch(PathBuf);

const SCRATCH: &str = "charonos-download-";

impl Scratch {
    fn new() -> Result<Self, String> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("{SCRATCH}{}-{count}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&folder)
            .map_err(|error| say("임시 폴더를 만들 수 없습니다: {}", &[&error]))?;
        Ok(Self(folder))
    }

    /// Clean up after a program that was closed in the middle of a download.
    fn remove_old() {
        let files = std::fs::read_dir(std::env::temp_dir());
        for file in files.into_iter().flatten().flatten() {
            let old = file
                .metadata()
                .and_then(|data| data.modified())
                .is_ok_and(|time| {
                    time.elapsed()
                        .is_ok_and(|age| age > Duration::from_secs(2 * 86400))
                });
            if old && file.file_name().to_string_lossy().starts_with(SCRATCH) {
                let _ = std::fs::remove_dir_all(file.path());
            }
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // A program that was just ended may hold its files for a moment.
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[derive(Default)]
struct Stop {
    stopped: AtomicBool,
    job: Mutex<Option<job::Job>>,
}

impl Stop {
    fn job(&self) -> std::sync::MutexGuard<'_, Option<job::Job>> {
        self.job.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn stop(&self) {
        let mut job = self.job();
        self.stopped.store(true, Ordering::Release);
        *job = None;
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    fn hold(&self, new: job::Job) {
        let mut job = self.job();
        if !self.is_stopped() {
            *job = Some(new);
        }
    }
}

/// yt-dlp starts itself a second time, and ffmpeg too: they have to end together.
#[cfg(windows)]
mod job {
    use std::{io, os::windows::io::AsRawHandle, process::Child, ptr::null};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::JobObjects::*,
    };

    /// Every program in it ends when it is dropped, also when this program ends.
    pub struct Job(HANDLE);

    // SAFETY: a job handle may be used and closed from every thread.
    unsafe impl Send for Job {}

    impl Job {
        pub fn new(child: &Child) -> io::Result<Self> {
            let check = |done: i32| match done {
                0 => Err(io::Error::last_os_error()),
                _ => Ok(()),
            };
            // SAFETY: the handles are open, and the settings are given with their real size.
            unsafe {
                let job = CreateJobObjectW(null(), null());
                if job.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let job = Self(job);
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                check(SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of_val(&limits) as u32,
                ))?;
                check(AssignProcessToJobObject(job.0, child.as_raw_handle()))?;
                Ok(job)
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle is open and is closed only here.
            unsafe { CloseHandle(self.0) };
        }
    }
}

#[cfg(not(windows))]
mod job {
    pub struct Job;

    impl Job {
        pub fn new(_: &std::process::Child) -> std::io::Result<Self> {
            Err(std::io::ErrorKind::Unsupported.into())
        }
    }
}

enum Said {
    Out(String),
    Error(String),
}

fn read_lines(from: impl Read, tell: impl Fn(String) -> bool) {
    let mut from = BufReader::new(from);
    loop {
        let mut line = Vec::new();
        match from.by_ref().take(LINE_LIMIT).read_until(b'\n', &mut line) {
            Ok(1..) => {}
            _ => return,
        }
        let line = String::from_utf8_lossy(&line).trim().to_owned();
        if !line.is_empty() && !tell(line) {
            return;
        }
    }
}

/// Run a program without a window until it ends. Tells whether it went well.
fn run(
    program: &Path,
    arguments: &[OsString],
    scratch: &Scratch,
    stop: &Stop,
    mut hear: impl FnMut(Said),
) -> Result<bool, String> {
    let mut command = Command::new(program);
    command
        .args(arguments)
        .current_dir(&scratch.0)
        .env("TEMP", &scratch.0)
        .env("TMP", &scratch.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
    }
    let failed = |error| say("yt-dlp를 실행할 수 없습니다: {}", &[&error]);
    let mut child = command.spawn().map_err(failed)?;
    match job::Job::new(&child) {
        Ok(job) => stop.hold(job),
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(failed(error));
        }
    }
    let (send, lines) = mpsc::channel();
    if let (Some(out), Some(error)) = (child.stdout.take(), child.stderr.take()) {
        let other = send.clone();
        std::thread::spawn(move || read_lines(out, |line| send.send(Said::Out(line)).is_ok()));
        std::thread::spawn(move || read_lines(error, |line| other.send(Said::Error(line)).is_ok()));
    }
    for line in lines {
        hear(line);
    }
    let status = child.wait().map_err(failed)?;
    *stop.job() = None;
    // Windows reports success for a program that ended with its job.
    Ok(status.success() && !stop.is_stopped())
}

// ---- Its own updates ----

#[derive(Debug, PartialEq)]
struct Release {
    version: String,
    url: String,
    size: usize,
    sha256: String,
}

/// Versions are dates, sometimes with another number behind them.
fn numbers(version: &str) -> Option<Vec<u32>> {
    let numbers: Option<Vec<_>> = version.trim().split('.').map(|n| n.parse().ok()).collect();
    numbers.filter(|numbers| numbers.len() >= 3)
}

fn read_release(release: &Value) -> Option<Release> {
    let version = release["tag_name"].as_str()?;
    numbers(version)?;
    let mut files = release["assets"].as_array()?.iter();
    let file = files.find(|file| file["name"] == TOOL)?;
    let url = file["browser_download_url"].as_str()?;
    let home = "https://github.com/yt-dlp/yt-dlp/releases/download/";
    let sha256 = file["digest"].as_str()?.strip_prefix("sha256:")?;
    url.starts_with(home).then(|| Release {
        version: version.into(),
        url: url.into(),
        size: file["size"].as_u64().unwrap_or(0) as usize,
        sha256: sha256.to_lowercase(),
    })
}

/// What a yt-dlp program says about itself.
fn version_of(program: &Path) -> Option<String> {
    let scratch = Scratch::new().ok()?;
    let mut version = None;
    let arguments = ["--ignore-config".into(), "--version".into()];
    let done = run(program, &arguments, &scratch, &Stop::default(), |said| {
        if let Said::Out(line) = said {
            version = Some(line);
        }
    });
    version.filter(|version| done == Ok(true) && numbers(version).is_some())
}

/// Replace the yt-dlp next to this program when there is a newer one. Gives the version that is
/// there afterwards and whether it is a new one, or nothing when there is none to look after.
pub fn update(program: &Path) -> Result<Option<(String, bool)>, String> {
    const LIMIT: usize = 128 << 20;
    let tool = program.with_file_name(TOOL);
    let Ok(present) = std::fs::read(&tool) else {
        return Ok(None);
    };
    let url = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest";
    let reply = net::get(url, 8 << 20, |_| {})?;
    let release = serde_json::from_slice(&reply)
        .ok()
        .and_then(|release| read_release(&release))
        .ok_or(tr("yt-dlp 배포 정보를 읽을 수 없습니다"))?;
    if sha256_of(&present) == release.sha256 {
        return Ok(Some((release.version, false)));
    }
    drop(present);
    if let Some(version) = version_of(&tool)
        && numbers(&version) >= numbers(&release.version)
    {
        return Ok(Some((version, false)));
    }
    let new = net::get(&release.url, release.size.min(LIMIT), |_| {})?;
    install(&tool, &new, &release, version_of)?;
    Ok(Some((release.version, true)))
}

/// Put the new program in the place of the old one, after it was checked and has proved to work.
fn install(
    tool: &Path,
    new: &[u8],
    release: &Release,
    version_of: impl Fn(&Path) -> Option<String>,
) -> Result<(), String> {
    if sha256_of(new) != release.sha256 {
        return Err(tr("받은 yt-dlp가 게시된 파일과 다릅니다").into());
    }
    let temp = tool.with_file_name(format!("yt-dlp-{}.new.exe", std::process::id()));
    let place = || {
        std::fs::write(&temp, new)
            .map_err(|error| say("프로그램 폴더에 쓸 수 없습니다: {}", &[&error]))?;
        let version = version_of(&temp).ok_or(tr("새 yt-dlp가 실행되지 않습니다"))?;
        if numbers(&version) != numbers(&release.version) {
            return Err(tr("새 yt-dlp의 버전이 다릅니다").into());
        }
        // The old one can't be replaced while it downloads something.
        let mut tries = 0;
        while let Err(error) = std::fs::rename(&temp, tool) {
            tries += 1;
            if tries == 40 {
                return Err(say("yt-dlp를 바꿀 수 없습니다: {}", &[&error]));
            }
            std::thread::sleep(Duration::from_millis(if cfg!(test) { 5 } else { 1500 }));
        }
        Ok(())
    };
    let placed: Result<(), String> = place();
    if placed.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    placed
}

// ---- What the video is ----

fn common_arguments(cookies: Option<&Path>, scratch: &Scratch) -> Result<Vec<OsString>, String> {
    let mut arguments: Vec<OsString> = [
        "--ignore-config",
        "--encoding",
        "UTF-8",
        "--no-colors",
        "--no-playlist",
        // A link to a whole list brings its first video only.
        "--playlist-items",
        "1",
        "--socket-timeout",
        "20",
    ]
    .map(Into::into)
    .into();
    if let Some(cookies) = cookies {
        // yt-dlp writes into this file, so it gets a copy.
        let copy = scratch.0.join("cookies.txt");
        std::fs::copy(cookies, &copy)
            .map_err(|error| say("쿠키 파일을 읽을 수 없습니다: {}", &[&error]))?;
        arguments.extend(["--cookies".into(), copy.into()]);
    }
    Ok(arguments)
}

fn describe(link: &str, cookies: Option<&Path>, stop: &Stop) -> Result<Info, String> {
    let program = downloader()?;
    check_link(link)?;
    Scratch::remove_old();
    let scratch = Scratch::new()?;
    let mut arguments = common_arguments(cookies, &scratch)?;
    arguments.extend(["--skip-download", "--dump-single-json", "--", link.trim()].map(Into::into));
    let (mut answer, mut errors) = (String::new(), Vec::new());
    let done = run(&program, &arguments, &scratch, stop, |said| match said {
        Said::Out(line) => answer = line,
        Said::Error(line) => errors.push(line),
    })?;
    if !done {
        return Err(explain(&errors));
    }
    serde_json::from_str(&answer)
        .ok()
        .and_then(|video| read_info(&video))
        .ok_or_else(|| tr("영상 정보를 읽지 못했습니다").into())
}

pub fn read_info(video: &Value) -> Option<Info> {
    let video = match video["entries"].as_array() {
        Some(entries) => entries.iter().find(|entry| entry.is_object())?,
        None => video,
    };
    let text = |value: &Value| value.as_str().map(str::trim).unwrap_or("").to_owned();
    let number = |value: &Value| value.as_f64().unwrap_or(0.0);
    let size = |value: &Value| {
        let side = |name: &str| number(&value[name]).round() as u32;
        (side("height"), side("width"), number(&value["fps"]))
    };
    let formats = video["formats"].as_array().into_iter().flatten();
    let pictures =
        formats.filter(|format| !matches!(format["vcodec"].as_str(), None | Some("none")));
    let mut sizes: Vec<_> = pictures.map(size).chain([size(video)]).collect();
    sizes.retain(|size| size.0 > 0);
    sizes.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    let mut details = Vec::new();
    if let Some(&(height, width, rate)) = sizes.first() {
        if width > 0 {
            details.push(format!("{width} × {height}"));
            let (mut a, mut b) = (width, height);
            while b != 0 {
                (a, b) = (b, a % b);
            }
            // 1366:768 says nothing to anybody.
            if height / a <= 32 {
                details.push(format!("{}:{}", width / a, height / a));
            }
        }
        if rate > 0.0 {
            details.push(format!("{}fps", (rate * 100.0).round() / 100.0));
        }
    }
    let mut length = text(&video["duration_string"]);
    if video["is_live"] == true {
        length = tr("실시간").into();
    }
    if !length.is_empty() && !length.contains(':') && length != tr("실시간") {
        length = say("{}초", &[&length]);
    }
    let mut heights: Vec<_> = sizes.iter().map(|size| size.0).collect();
    heights.dedup();
    let title = text(&video["title"]);
    let last = video["thumbnails"].as_array().and_then(|list| list.last());
    let picture = video["thumbnail"]
        .as_str()
        .or_else(|| last?["url"].as_str())
        .map(str::to_owned);
    Some(Info {
        title: if title.is_empty() {
            tr("제목 없는 영상").into()
        } else {
            title
        },
        by: text(&video["uploader"]),
        length,
        details: details.join("  ·  "),
        heights,
        picture,
    })
}

/// The picture is named by a stranger, so it may come only from a public server, and is not
/// opened when it is too large.
fn fetch_picture(link: &str) -> Option<ColorImage> {
    let link = match link.strip_prefix("http://") {
        Some(rest) => format!("https://{rest}"),
        None => link.to_owned(),
    };
    let allowed = |host: &str| check_link(&format!("https://{host}/")).is_ok();
    let bytes = net::get_from(&link, PICTURE_LIMIT, allowed, |_| {}).ok()?;
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    let image = reader.decode().ok()?.thumbnail(720, 720).into_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, image.as_raw()))
}

// ---- The download ----

fn formats(kind: Kind, height: u32, joins: bool) -> String {
    let limit = match height {
        0 => String::new(),
        height => format!("[height={height}]"),
    };
    // Without ffmpeg only files that this program can join itself are of use.
    let (own_video, own_sound) = if joins {
        ("", "")
    } else {
        ("[ext=mp4][protocol^=http]", "[ext=m4a][protocol^=http]")
    };
    match kind {
        Kind::Both => format!("bv*{own_video}{limit}+ba{own_sound}/b{limit}"),
        Kind::Video => format!("bv{own_video}{limit}/bv*{own_video}{limit}/b{limit}"),
        Kind::Audio => format!(
            "ba[ext=m4a]{}/ba/b",
            if joins { "" } else { "[protocol^=http]" }
        ),
    }
}

fn download_arguments(order: &Order, ffmpeg: Option<&Path>) -> Vec<OsString> {
    // Each quality gets a name of its own, or yt-dlp would bring the old file again.
    let kind = match order.kind {
        Kind::Both => "%(height& {}p|)s",
        Kind::Video => "%(height& {}p|)s 영상만",
        Kind::Audio => " 소리만",
    };
    let progress = "%(progress._percent_str)s|%(progress._speed_str)s|%(progress._eta_str)s";
    let mut arguments: Vec<OsString> = [
        "--newline",
        "--progress",
        "--no-quiet",
        "--progress-delta",
        "0.3",
        "--progress-template",
        &format!("download:{PROGRESS}{progress}"),
        "--print",
        &format!("after_move:{PARTS}%(requested_formats.:.filepath)j"),
        "--print",
        &format!("after_move:{FILE}%(filepath)s"),
        "-f",
        &formats(order.kind, order.height, ffmpeg.is_some()),
        // The original language, then the best picture, in the form that is easiest to play.
        "-S",
        "lang,res,fps,hdr:SDR,vcodec:h264,acodec:aac",
        "--merge-output-format",
        "mp4/mkv",
        "-o",
        &format!("%(title).180B [%(id)s]{kind}.%(ext)s"),
        "-P",
    ]
    .map(Into::into)
    .into();
    arguments.push(order.folder.clone().into());
    if let Some(ffmpeg) = ffmpeg {
        arguments.extend(["--ffmpeg-location".into(), ffmpeg.into()]);
    }
    arguments.extend(["--".into(), order.link.trim().into()]);
    arguments
}

/// Follows what yt-dlp says while it works.
#[derive(Default)]
struct Reader {
    /// How many files are to come, and which one is coming.
    count: usize,
    current: usize,
    parts: Vec<PathBuf>,
    file: Option<PathBuf>,
}

impl Reader {
    fn read(&mut self, line: &str) -> Option<Stage> {
        if let Some(progress) = line.strip_prefix(PROGRESS) {
            return Some(self.progress(progress));
        }
        if let Some(parts) = line.strip_prefix(PARTS) {
            let parts: Option<Vec<Option<PathBuf>>> = serde_json::from_str(parts).ok();
            self.parts = parts.into_iter().flatten().flatten().collect();
        } else if let Some(file) = line.strip_prefix(FILE) {
            self.file = Some(file.into());
        } else if let Some((_, formats)) = line.split_once(" format(s): ") {
            self.count = formats.split('+').count();
        } else if line.starts_with("[download] Destination: ") {
            self.current += 1;
        } else if line.starts_with("[Merger]") || line.starts_with("[Fixup") {
            return Some(Stage::Joining);
        }
        None
    }

    fn progress(&self, line: &str) -> Stage {
        let mut values = line.split('|').map(str::trim);
        let mut value = || {
            let value = values.next().unwrap_or("");
            let known = !value.is_empty() && value != "NA" && !value.contains("Unknown");
            known.then_some(value)
        };
        let percent = value().and_then(|text| text.trim_end_matches('%').parse::<f32>().ok());
        let part = (percent.unwrap_or(0.0) / 100.0).clamp(0.0, 1.0);
        let (mut about, mut part) = (vec![tr("받는 중").to_owned()], part);
        if self.count > 1 {
            // The picture is by far the larger file.
            let sound = self.current > 1;
            about[0] = if sound {
                tr("소리 받는 중")
            } else {
                tr("영상 받는 중")
            }
            .into();
            part = if sound {
                0.92 + part * 0.07
            } else {
                part * 0.92
            };
        }
        about.extend(value().map(str::to_owned));
        about.extend(value().map(|left| say("{} 남음", &[&left])));
        Stage::Loading(part, about.join("  ·  "))
    }
}

/// Say in plain words what went wrong.
fn explain(errors: &[String]) -> String {
    let error = errors.iter().rev().find(|line| line.starts_with("ERROR:"));
    let Some(error) = error.or(errors.last()) else {
        return tr("yt-dlp가 이유를 알리지 않고 끝났습니다").into();
    };
    let known = [
        (
            "Requested format is not available",
            tr("받을 수 있는 형식이 없습니다. 다른 해상도나 최신 yt-dlp.exe로 시도하세요"),
        ),
        ("Unsupported URL", tr("지원하지 않는 링크입니다")),
        ("Private video", tr("비공개 영상입니다")),
        (
            "Sign in to confirm",
            tr("로그인이 필요한 영상입니다. 쿠키 파일을 선택하고 다시 시도하세요"),
        ),
        (
            "cookies",
            tr("로그인이 필요한 영상입니다. 쿠키 파일을 선택하고 다시 시도하세요"),
        ),
        ("Video unavailable", tr("볼 수 없는 영상입니다")),
        ("getaddrinfo failed", tr("인터넷에 연결할 수 없습니다")),
        ("No space left", tr("저장할 공간이 부족합니다")),
    ];
    match known.iter().find(|(text, _)| error.contains(text)) {
        Some((_, plain)) => (*plain).into(),
        None => error.trim_start_matches("ERROR:").trim().into(),
    }
}

fn fetch(order: &Order, stop: &Stop, tell: &dyn Fn(News)) -> Result<PathBuf, String> {
    let program = downloader()?;
    check_link(&order.link)?;
    let folder = std::path::absolute(&order.folder)
        .and_then(|folder| std::fs::create_dir_all(&folder).map(|()| folder))
        .map_err(|error| say("저장할 폴더를 만들 수 없습니다: {}", &[&error]))?;
    let order = Order {
        folder,
        ..order.clone()
    };
    let ffmpeg = find_program("ffmpeg.exe");
    let scratch = Scratch::new()?;
    let mut arguments = common_arguments(order.cookies.as_deref(), &scratch)?;
    arguments.extend(download_arguments(&order, ffmpeg.as_deref()));
    let (mut reader, mut errors) = (Reader::default(), Vec::new());
    let done = run(&program, &arguments, &scratch, stop, |said| {
        let line = match &said {
            Said::Out(line) | Said::Error(line) => line,
        };
        if let Some(stage) = reader.read(line) {
            tell(News::Stage(stage));
        }
        if !line.starts_with("CHARONOS_") {
            tell(News::Log(line.clone()));
        }
        if let Said::Error(line) = said {
            errors.push(line);
        }
    })?;
    if stop.is_stopped() {
        return Err(tr("취소했습니다").into());
    }
    if !done {
        return Err(explain(&errors));
    }
    let file = reader.file.ok_or(tr("받은 파일을 찾을 수 없습니다"))?;
    if !file.is_file() && reader.parts.len() == 2 && reader.parts.iter().all(|part| part.is_file())
    {
        tell(News::Stage(Stage::Joining));
        join(&reader.parts, &file, stop)
            .map_err(|error| say("영상과 소리를 합치지 못했습니다: {}", &[&error]))?;
        for part in &reader.parts {
            let _ = std::fs::remove_file(part);
        }
    }
    if file.is_file() {
        Ok(file)
    } else {
        Err(tr("받은 파일을 찾을 수 없습니다").into())
    }
}

/// Put the picture of one MP4 file and the sound of another into a new file, as they are.
fn join(parts: &[PathBuf], to: &Path, stop: &Stop) -> Result<(), String> {
    let text = |error: mp4::Error| error.to_string();
    let temp = to.with_extension("joining");
    let write = || {
        let file = File::create(&temp).map_err(|error| error.to_string())?;
        let options = mp4::WriterOptions::new(mp4::Brand::Mp4);
        let mut writer = mp4::Mp4Writer::new(BufWriter::new(file), options).map_err(text)?;
        let mut tracks = Vec::new();
        for (path, kind) in parts
            .iter()
            .zip([mp4::TrackKind::Video, mp4::TrackKind::Audio])
        {
            let reader = FileReader::open(path).map_err(|error| error.to_string())?;
            let file = mp4::open(ContainerReader(&reader)).map_err(text)?;
            let index = file.track_of_kind(kind).ok_or(tr("트랙이 없습니다"))?;
            let track = &file.tracks[index];
            let entry = track.entries.first().ok_or(tr("형식을 알 수 없습니다"))?;
            let mut config = mp4::TrackConfig::new(entry.clone(), track.timescale);
            config.language.clone_from(&track.language);
            config.media_start = (track.edit_offset < 0).then_some(-track.edit_offset);
            let to = writer.add_track(config).map_err(text)?;
            tracks.push((reader, file, index, to, 0_usize));
        }
        // Whatever comes first in time is written first, so both can be read in one go.
        loop {
            if stop.is_stopped() {
                return Err(tr("취소했습니다").into());
            }
            let time = |(_, file, index, _, next): &(_, mp4::Mp4File, usize, _, usize)| {
                let track = &file.tracks[*index];
                let sample = track.samples.get(*next)?;
                Some(sample.dts as f64 / f64::from(track.timescale.max(1)))
            };
            let first = tracks
                .iter_mut()
                .filter_map(|track| Some((time(track)?, track)))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let Some((_, (reader, file, index, to, next))) = first else {
                break;
            };
            let sample = file.tracks[*index].samples[*next];
            let bytes = file
                .read_sample(&ContainerReader(&*reader as &dyn ByteReader), *index, *next)
                .map_err(text)?;
            *next += 1;
            let sample = mp4::WriteSample {
                data: &bytes,
                duration: sample.duration,
                composition_offset: (sample.pts - sample.dts) as i32,
                is_sync: sample.is_sync,
            };
            writer.write_sample(*to, sample).map_err(text)?;
        }
        writer.finish().map_err(text)?;
        Ok(())
    };
    let written =
        write().and_then(|()| std::fs::rename(&temp, to).map_err(|error| error.to_string()));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_links_are_used() {
        assert_eq!(address(" https://a.b/c "), Some(("a.b", 443)));
        assert_eq!(address("HTTP://a.b:81?x@y"), Some(("a.b", 81)));
        assert_eq!(address("https://[::1]/a"), Some(("[::1]", 443)));
        for bad in [
            "",
            "a.b/c",
            "ftp://a.b/c",
            "file:///c:/a",
            "https://",
            "https:///a",
            "https://user@a.b/",
            "https://a.b/ --exec x",
            "https://a.b\\@c.d\u{7}",
            "--exec=https",
        ] {
            assert_eq!(address(bad), None, "{bad}");
        }
        for (ip, public) in [
            ("8.8.8.8", true),
            ("172.15.0.1", true),
            ("100.63.0.1", true),
            ("2606:4700::1111", true),
            ("0.0.0.0", false),
            ("10.1.2.3", false),
            ("100.64.0.1", false),
            ("127.0.0.1", false),
            ("169.254.169.254", false),
            ("172.31.0.1", false),
            ("192.168.0.1", false),
            ("192.0.2.1", false),
            ("224.0.0.1", false),
            ("255.255.255.255", false),
            ("::", false),
            ("::1", false),
            ("fe80::1", false),
            ("fd00::1", false),
            ("::ffff:10.0.0.1", false),
            ("2001:db8::1", false),
        ] {
            assert_eq!(is_public(ip.parse().unwrap()), public, "{ip}");
        }
        // Another way to write 127.0.0.1.
        for local in [
            "http://127.0.0.1/",
            "http://2130706433/",
            "http://[::1]/",
            "http://localhost/",
        ] {
            assert!(check_link(local).is_err(), "{local}");
        }
    }

    #[test]
    fn the_description_of_a_video_is_read() {
        let video = serde_json::json!({
            "title": "새 영상", "width": 1920, "height": 1080, "fps": 30,
            "duration_string": "1:02", "uploader": "누군가",
            "thumbnails": [{"url": "https://a.b/1.jpg"}, {"url": "https://a.b/2.jpg"}],
            "formats": [
                {"vcodec": "none", "height": 9000},
                {"vcodec": "avc1", "height": 1080, "width": 1920, "fps": 30},
                {"vcodec": "vp9", "height": 2160, "width": 3840, "fps": 59.94},
                {"vcodec": "vp9", "height": 1080, "width": 1920, "fps": 60},
                {"height": 48},
            ],
        });
        let info = read_info(&video).unwrap();
        assert_eq!(info.title, "새 영상");
        assert_eq!(info.details, "3840 × 2160  ·  16:9  ·  59.94fps");
        assert_eq!(info.heights, [2160, 1080]);
        assert_eq!((info.length.as_str(), info.by.as_str()), ("1:02", "누군가"));
        assert_eq!(info.picture.as_deref(), Some("https://a.b/2.jpg"));
        let list = serde_json::json!({"entries": [null, video]});
        assert_eq!(read_info(&list), Some(info));
        let empty = read_info(&serde_json::json!({})).unwrap();
        assert_eq!((empty.details.as_str(), empty.heights.len()), ("", 0));
    }

    #[test]
    fn the_right_files_are_asked_for() {
        assert_eq!(formats(Kind::Both, 0, true), "bv*+ba/b");
        assert_eq!(
            formats(Kind::Both, 720, true),
            "bv*[height=720]+ba/b[height=720]"
        );
        assert_eq!(
            formats(Kind::Video, 1080, true),
            "bv[height=1080]/bv*[height=1080]/b[height=1080]"
        );
        assert!(formats(Kind::Both, 720, false).starts_with("bv*[ext=mp4]"));
        let order = Order {
            link: " https://a.b/c ".into(),
            kind: Kind::Audio,
            height: 0,
            cookies: None,
            folder: "C:/100%(x)s".into(),
        };
        let arguments = download_arguments(&order, None);
        // The link can't be taken for an option, nor the folder for a pattern.
        let [.., dashes, link] = &arguments[..] else {
            panic!()
        };
        assert_eq!(
            (dashes.to_str(), link.to_str()),
            (Some("--"), Some("https://a.b/c"))
        );
        let folder = arguments.iter().position(|a| a == "-P").unwrap() + 1;
        assert_eq!(arguments[folder], "C:/100%(x)s");
    }

    #[test]
    fn the_progress_is_followed() {
        let mut reader = Reader::default();
        assert_eq!(
            reader.read("[info] x: Downloading 1 format(s): 136+140"),
            None
        );
        assert_eq!(reader.read("[download] Destination: a.f136.mp4"), None);
        let Some(Stage::Loading(part, text)) =
            reader.read("CHARONOS_PROGRESS: 50.0%|  53.69MiB/s|00:12")
        else {
            panic!()
        };
        assert!((part - 0.46).abs() < 0.001);
        assert_eq!(text, "영상 받는 중  ·  53.69MiB/s  ·  00:12 남음");
        reader.read("[download] Destination: a.f140.m4a");
        assert_eq!(
            reader.read("CHARONOS_PROGRESS:  0.0%| Unknown B/s|Unknown"),
            Some(Stage::Loading(0.92, "소리 받는 중".into()))
        );
        assert_eq!(
            reader.read("[Merger] Merging formats"),
            Some(Stage::Joining)
        );
        reader.read(r#"CHARONOS_PARTS:["C:\\\ud55c\\a.mp4", "b.m4a"]"#);
        assert_eq!(
            reader.parts,
            [Path::new(r"C:\한\a.mp4"), Path::new("b.m4a")]
        );
        reader.read("CHARONOS_PARTS:NA");
        assert!(reader.parts.is_empty());
        reader.read(r"CHARONOS_FILE:C:\한\a.mp4");
        assert_eq!(reader.file.as_deref(), Some(Path::new(r"C:\한\a.mp4")));

        let errors = ["ERROR: [x] Private video. Sign in".into(), "bye".into()];
        assert_eq!(explain(&errors), "비공개 영상입니다");
        assert_eq!(explain(&["ERROR: odd".into()]), "odd");
    }

    #[test]
    fn a_newer_ytdlp_is_recognised() {
        let release = |tag: &str, url: &str| {
            read_release(&serde_json::json!({"tag_name": tag, "assets": [
                {"name": "yt-dlp"},
                {"name": "yt-dlp.exe", "browser_download_url": url, "size": 7, "digest": "sha256:AB"},
            ]}))
        };
        let url = "https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.12/yt-dlp.exe";
        let found = release("2026.12.12", url).unwrap();
        assert_eq!(
            (found.version.as_str(), found.sha256.as_str()),
            ("2026.12.12", "ab")
        );
        assert_eq!(release("latest", url), None);
        assert_eq!(release("2026.12.12", "https://a.b/yt-dlp.exe"), None);
        assert!(numbers("2026.12.12") > numbers("2026.10.26"));
        assert!(numbers("2026.12.12.232904") > numbers("2026.12.12"));
        assert!(numbers("2027.01.02") > numbers("2026.12.31"));
    }

    #[test]
    fn only_a_checked_and_working_ytdlp_is_installed() {
        let scratch = Scratch::new().unwrap();
        let tool = scratch.0.join(TOOL);
        std::fs::write(&tool, "old").unwrap();
        let release = Release {
            version: "2026.12.12".into(),
            url: String::new(),
            size: 3,
            sha256: sha256_of(b"new"),
        };
        let says = |version: &'static str| move |_: &Path| Some(version.to_owned());
        let good = says("2026.12.12");
        assert!(install(&tool, b"bad", &release, good).is_err());
        assert!(install(&tool, b"new", &release, |_| None).is_err());
        assert!(install(&tool, b"new", &release, says("2026.10.26")).is_err());
        assert_eq!(std::fs::read(&tool).unwrap(), b"old");
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // As if it was running.
            let used = File::options()
                .read(true)
                .share_mode(1)
                .open(&tool)
                .unwrap();
            assert!(install(&tool, b"new", &release, good).is_err());
            drop(used);
            assert_eq!(std::fs::read(&tool).unwrap(), b"old");
        }
        assert_eq!(std::fs::read_dir(&scratch.0).unwrap().count(), 1);
        install(&tool, b"new", &release, good).unwrap();
        assert_eq!(std::fs::read(&tool).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&scratch.0).unwrap().count(), 1);
        assert_eq!(update(&scratch.0.join("none/app.exe")), Ok(None));
    }

    /// A program that starts another one, as yt-dlp does.
    #[cfg(windows)]
    #[test]
    fn stopping_ends_every_program() {
        let windows = PathBuf::from(std::env::var_os("WINDIR").unwrap()).join("System32");
        let stop = Arc::new(Stop::default());
        let stopper = stop.clone();
        let scratch = Scratch::new().unwrap();
        let folder = scratch.0.clone();
        let began = std::time::Instant::now();
        let ping = windows.join("PING.EXE");
        let arguments = [
            "/c".into(),
            ping.into(),
            "-n".into(),
            "60".into(),
            "127.0.0.1".into(),
        ];
        let mut heard = 0;
        let done = run(
            &windows.join("cmd.exe"),
            &arguments,
            &scratch,
            &stop,
            |_| {
                heard += 1;
                stopper.stop();
            },
        );
        assert_eq!(done, Ok(false));
        assert!(heard > 0 && began.elapsed().as_secs() < 20);
        drop(scratch);
        assert!(!folder.exists());
    }

    #[test]
    fn picture_and_sound_are_joined() {
        let clip =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/numbered-29.97-coarse.mp4");
        let scratch = Scratch::new().unwrap();
        let to = scratch.0.join("한글.mp4");
        join(&[clip.clone(), clip.clone()], &to, &Stop::default()).unwrap();
        let tracks = |path: &Path| {
            let reader = FileReader::open(path).unwrap();
            let file = mp4::open(ContainerReader(&reader)).unwrap();
            let kinds = [mp4::TrackKind::Video, mp4::TrackKind::Audio];
            kinds.map(|kind| {
                let index = file.track_of_kind(kind).unwrap();
                let track = &file.tracks[index];
                let samples = 0..track.samples.len();
                let shown = |i: usize| {
                    let sample = track.samples[i];
                    let bytes = file
                        .read_sample(&ContainerReader(&reader), index, i)
                        .unwrap();
                    (sample.pts + track.edit_offset, sample.is_sync, bytes)
                };
                (track.timescale, samples.map(shown).collect::<Vec<_>>())
            })
        };
        assert!(tracks(&clip) == tracks(&to));
        assert!(!to.with_extension("joining").exists());
        let stopped = Stop::default();
        stopped.stop();
        let to = scratch.0.join("b.mp4");
        assert!(join(&[clip.clone(), clip], &to, &stopped).is_err());
        assert_eq!(std::fs::read_dir(&scratch.0).unwrap().count(), 1);
    }

    #[test]
    #[ignore = "needs the internet and yt-dlp.exe on the PATH"]
    fn the_real_ytdlp_is_checked_and_put_in_place() {
        let url = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest";
        let reply = net::get(url, 8 << 20, |_| {}).unwrap();
        let latest = read_release(&serde_json::from_slice(&reply).unwrap()).unwrap();
        let program = std::fs::read(downloader().unwrap()).unwrap();
        let scratch = Scratch::new().unwrap();
        let tool = scratch.0.join(TOOL);
        std::fs::write(&tool, &program).unwrap();
        let version = version_of(&tool).unwrap();
        println!("{version} here, {latest:?} there");
        let release = Release {
            sha256: sha256_of(&program),
            version,
            ..latest
        };
        std::fs::write(&tool, "old").unwrap();
        install(&tool, &program, &release, version_of).unwrap();
        assert!(std::fs::read(&tool).unwrap() == program);
        assert_eq!(std::fs::read_dir(&scratch.0).unwrap().count(), 1);
    }

    #[test]
    #[ignore = "joins the MP4 clips in the folder named by CHARONOS_CLIPS"]
    fn every_codec_is_joined() {
        let folder = PathBuf::from(std::env::var_os("CHARONOS_CLIPS").expect("CHARONOS_CLIPS"));
        let scratch = Scratch::new().unwrap();
        for file in std::fs::read_dir(folder).unwrap() {
            let clip = file.unwrap().path();
            let name = crate::media::file_name(&clip);
            if !name.ends_with(".mp4") {
                continue;
            }
            let to = scratch.0.join(&name);
            join(&[clip.clone(), clip.clone()], &to, &Stop::default()).expect(&name);
            let open = |path: &Path| crate::media::Clip::open(path.into()).unwrap();
            let (old, new) = (open(&clip), open(&to));
            assert_eq!((old.last_frame, old.size()), (new.last_frame, new.size()));
            let picture = |clip: &crate::media::Clip| {
                let time = clip.time(clip.last_frame / 2);
                crate::media::decode_original(&*clip.source, time).unwrap()
            };
            assert!(picture(&old) == picture(&new), "{name}");
            let sound = |clip: &crate::media::Clip| {
                let sound = clip.source.audio(24_000, 4_800, 48_000).unwrap();
                sound.channels[0].clone()
            };
            assert!(sound(&old) == sound(&new), "{name}");
            println!("{name} joined");
        }
    }

    #[test]
    #[ignore = "needs the internet and yt-dlp.exe on the PATH"]
    fn a_real_video_arrives() {
        let scratch = Scratch::new().unwrap();
        let (stop, link) = (
            Stop::default(),
            "https://www.youtube.com/watch?v=jNQXAC9IVRw",
        );
        let info = describe(link, None, &stop).unwrap();
        println!("{info:?}, ffmpeg {:?}", find_program("ffmpeg.exe"));
        assert!(!info.heights.is_empty());
        assert!(fetch_picture(info.picture.as_deref().unwrap()).is_some());
        for (kind, height) in [
            (Kind::Both, 144),
            (Kind::Both, 0),
            (Kind::Video, 0),
            (Kind::Audio, 0),
        ] {
            let order = Order {
                link: link.into(),
                kind,
                height,
                cookies: None,
                folder: scratch.0.join("한글 100%(x)s"),
            };
            let stages = std::cell::Cell::new(0);
            let file = fetch(&order, &stop, &|news| match news {
                News::Log(line) => println!("  {line}"),
                News::Stage(stage) => {
                    stages.set(stages.get() + 1);
                    println!("  {stage:?}");
                }
                _ => {}
            })
            .unwrap();
            let clip = crate::media::Clip::open(file.clone()).unwrap();
            println!("{file:?} {:?} sound {}", clip.size(), clip.has_audio());
            assert_eq!(clip.size().is_some(), kind != Kind::Audio);
            assert_eq!(clip.has_audio(), kind != Kind::Video);
            assert!(stages.get() > 0);
        }
        let folder = std::fs::read_dir(scratch.0.join("한글 100%(x)s")).unwrap();
        assert_eq!(folder.count(), 4);
        let gone = describe("https://www.youtube.com/watch?v=aaaaaaaaaaa", None, &stop);
        println!("{gone:?}");
        assert!(gone.is_err());
    }
}

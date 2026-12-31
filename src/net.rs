//! Fetches files over HTTPS with what Windows brings along, including its proxy settings.

/// Hosts a release and its files may come from.
use crate::lang::{say, tr};
const HOSTS: [&str; 5] = [
    "github.com",
    "api.github.com",
    "objects.githubusercontent.com",
    "github-releases.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

/// The host and the path of an address that may be used.
fn split(url: &str, allowed: impl Fn(&str) -> bool) -> Result<(&str, &str), String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or(tr("안전하지 않은 주소"))?;
    let (host, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    if host.contains(['@', ':', '\\']) || !allowed(host) {
        return Err(say("허용되지 않은 서버: {}", &[&host]));
    }
    // What follows a # is for the reader of a page only.
    let path = path.split('#').next().unwrap_or("");
    if path.is_empty() {
        return Ok((host, "/"));
    }
    if !path.starts_with('/') {
        return Err(tr("잘못된 주소").into());
    }
    Ok((host, path))
}

/// Fetch a file of a release of at most `limit` bytes. `progress` hears how much has arrived.
pub fn get(url: &str, limit: usize, progress: impl Fn(usize)) -> Result<Vec<u8>, String> {
    get_from(url, limit, |host| HOSTS.contains(&host), progress)
}

/// Fetch a file from the hosts that are allowed.
pub fn get_from(
    url: &str,
    limit: usize,
    allowed: impl Fn(&str) -> bool,
    progress: impl Fn(usize),
) -> Result<Vec<u8>, String> {
    let mut url = url.to_owned();
    // Every step of a redirection is checked before anything is sent there.
    for _ in 0..6 {
        let (host, path) = split(&url, &allowed)?;
        match system::request(host, path, limit, &progress)? {
            system::Reply::Body(body) => return Ok(body),
            system::Reply::Moved(to) => url = to,
        }
    }
    Err(tr("주소가 너무 많이 바뀝니다").into())
}

#[cfg(windows)]
mod system {
    use crate::lang::{say, tr};
    use std::{
        ffi::c_void,
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::Networking::WinHttp::*;

    pub enum Reply {
        Body(Vec<u8>),
        Moved(String),
    }

    struct Handle(*mut c_void);

    impl Handle {
        fn new(handle: *mut c_void) -> Result<Self, String> {
            if handle.is_null() {
                return Err(failure());
            }
            Ok(Self(handle))
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle is open and is closed only here.
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }

    fn failure() -> String {
        let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        match code {
            12002 => tr("서버가 응답하지 않습니다").into(),
            12007 | 12029 | 12030 => tr("인터넷에 연결할 수 없습니다").into(),
            12175 => tr("안전한 연결을 만들 수 없습니다").into(),
            _ => say("연결 오류 {}", &[&code]),
        }
    }

    fn check(done: i32) -> Result<(), String> {
        if done == 0 { Err(failure()) } else { Ok(()) }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    pub fn request(
        host: &str,
        path: &str,
        limit: usize,
        progress: &impl Fn(usize),
    ) -> Result<Reply, String> {
        let agent = wide(concat!("Charonos2/", env!("CARGO_PKG_VERSION")));
        let (host, path, verb) = (wide(host), wide(path), wide("GET"));
        // SAFETY: every text ends with a zero and lives through its call; the handles are checked
        // and closed in reverse order; every buffer is given with its real size.
        unsafe {
            let session = Handle::new(WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                null(),
                null(),
                0,
            ))?;
            check(WinHttpSetTimeouts(session.0, 15000, 15000, 15000, 30000))?;
            let server = Handle::new(WinHttpConnect(session.0, host.as_ptr(), 443, 0))?;
            let request = Handle::new(WinHttpOpenRequest(
                server.0,
                verb.as_ptr(),
                path.as_ptr(),
                null(),
                null(),
                null(),
                WINHTTP_FLAG_SECURE,
            ))?;
            let disabled = WINHTTP_DISABLE_REDIRECTS;
            check(WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_DISABLE_FEATURE,
                (&raw const disabled).cast(),
                size_of_val(&disabled) as u32,
            ))?;
            check(WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0))?;
            check(WinHttpReceiveResponse(request.0, null_mut()))?;

            let (mut status, mut size) = (0_u32, 4_u32);
            check(WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&raw mut status).cast(),
                &mut size,
                null_mut(),
            ))?;
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                let mut to = vec![0_u16; 8192];
                let mut size = (to.len() * 2) as u32;
                check(WinHttpQueryHeaders(
                    request.0,
                    WINHTTP_QUERY_LOCATION,
                    null(),
                    to.as_mut_ptr().cast(),
                    &mut size,
                    null_mut(),
                ))?;
                return Ok(Reply::Moved(String::from_utf16_lossy(
                    &to[..size as usize / 2],
                )));
            }
            if status != 200 {
                return Err(match status {
                    403 | 429 => {
                        tr("GitHub 요청 한도를 넘었습니다. 잠시 뒤 다시 시도하세요").into()
                    }
                    404 => tr("아직 공개된 릴리즈가 없습니다").into(),
                    _ => say("서버 응답 {}", &[&status]),
                });
            }
            let mut body = Vec::new();
            let mut part = vec![0_u8; 64 << 10];
            loop {
                let mut read = 0;
                check(WinHttpReadData(
                    request.0,
                    part.as_mut_ptr().cast(),
                    part.len() as u32,
                    &mut read,
                ))?;
                if read == 0 {
                    return Ok(Reply::Body(body));
                }
                body.extend_from_slice(&part[..read as usize]);
                if body.len() > limit {
                    return Err(tr("파일이 예상보다 큽니다").into());
                }
                progress(body.len());
            }
        }
    }
}

#[cfg(not(windows))]
mod system {
    use crate::lang::tr;
    pub enum Reply {
        Body(Vec<u8>),
        Moved(String),
    }

    pub fn request(_: &str, _: &str, _: usize, _: &impl Fn(usize)) -> Result<Reply, String> {
        Err(tr("이 시스템에서는 업데이트를 지원하지 않습니다").into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_release_servers_are_asked() {
        let split = |url| split(url, |host| HOSTS.contains(&host));
        assert_eq!(split("https://github.com/a/b"), Ok(("github.com", "/a/b")));
        assert_eq!(split("https://github.com"), Ok(("github.com", "/")));
        for bad in [
            "http://github.com/a",
            "https://github.com.evil.example/a",
            "https://github.com@evil.example/a",
            "https://github.com:81/a",
            "file:///c:/a",
        ] {
            assert!(split(bad).is_err(), "{bad}");
        }
    }
}

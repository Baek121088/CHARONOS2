# CHARONOS

영상을 프레임 단위로 재생하고, 비교하고, 그 위에 주석을 그리는 Windows용 리뷰 도구입니다.
A review tool for Windows: play videos frame by frame, compare them and draw on them.

## 설치 / Install

[Releases](https://github.com/Baek121088/CHARONOS2/releases)에서 `CHARONOS-Setup.exe`를 받아 실행하세요.
설치 없이 쓰려면 `Charonos-Player-Windows-x64.zip`을 풀어 `Charonos-Player.exe`를 실행하면 됩니다.

Download `CHARONOS-Setup.exe` from the releases, or unpack the zip to use it without installing.

- Windows 10 이상, 64비트 / Windows 10 or later, 64-bit
- OpenGL 2.0 이상 / OpenGL 2.0 or later
- 서명되지 않은 프로그램이라 Windows가 경고를 보일 수 있습니다. / The program isn't signed, so Windows may show a warning.

## 기능 / Features

- 프레임 단위 재생, 구간 반복, 여러 영상 비교 / Frame by frame playback, loops, comparing several videos
- 펜, 도형, 텍스트 주석과 어니언 스킨 / Pen, shape and text markup, onion skin
- 구도 격자 / Composition grids
- MP4 (H.264, H.265, AV1), ProRes, DNxHR, GIF, 이미지, 오디오 내보내기 / Export to these formats, pictures and sound
- 동영상 다운로드 / Video downloads (yt-dlp)
- 한국어, English, 日本語, 简体中文

## 빌드 / Build

[Rust](https://rustup.rs)와 Visual Studio C++ 빌드 도구가 필요합니다.
Needs Rust and the Visual Studio C++ build tools.

```
cargo run --release
cargo test --release
```

배포 파일은 [yt-dlp.exe](https://github.com/yt-dlp/yt-dlp/releases)를 이 폴더에 두고 만듭니다.
To make the files of a release, put yt-dlp.exe into this folder first:

```
powershell -ExecutionPolicy Bypass -File build.ps1
```

## 라이선스 / License

[Apache License 2.0](LICENSE). 사용한 라이브러리와 글꼴은 [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)에 있습니다.
Libraries and fonts have their own licenses, listed in that file.

배포 파일에는 별도 프로그램인 yt-dlp가 들어 있으며 GPL-3.0 이상이 적용됩니다([yt-dlp-LICENSE.txt](yt-dlp-LICENSE.txt)).
Releases come with yt-dlp, a separate program under GPL-3.0 or later.

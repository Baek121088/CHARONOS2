<p align="center"><img src="assets/icon.png" width="84" alt=""></p>

<h1 align="center">CHARONOS 2</h1>

<p align="center">
  <b>한 프레임씩 넘겨 보고, 그 위에 그리고, 두 테이크를 나란히 비교하세요.</b><br>
  애니메이터를 위한 Windows용 무료 오픈소스 리뷰 도구입니다. Rust로 만들었습니다.
</p>

<p align="center">
  <a href="https://github.com/Baek121088/CHARONOS2/releases/latest"><img alt="download" src="https://img.shields.io/github/v/release/Baek121088/CHARONOS2?label=download&color=5f7c66"></a>
  <img alt="Windows 10/11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-444">
  <a href="LICENSE"><img alt="Apache 2.0 License" src="https://img.shields.io/badge/license-Apache%202.0-444"></a>
  <a href="https://discord.gg/YERpe9RBXU"><img alt="Discord" src="https://img.shields.io/badge/Discord-join-5865F2?logo=discord&logoColor=white"></a>
  <a href="https://www.youtube.com/@BAEK_19nm"><img alt="YouTube" src="https://img.shields.io/badge/YouTube-BAEK__19nm-FF0000?logo=youtube&logoColor=white"></a>
</p>

<p align="center"><a href="README.md">English</a> · <b>한국어</b></p>

![CHARONOS 뷰어에서 여우가 뛰고 프레임마다 주석이 나타나는 모습](docs/images/playing.webp)

<p align="center"><sub>이 페이지를 위해 만든 짧은 애니메이션을 실제 프로그램에서 넘겨 본 화면입니다.</sub></p>

## CHARONOS가 좋은 이유

**한 프레임도 놓치지 않습니다.** 방향키로 한 프레임씩 넘기고, 구간을 반복하고, 0.25배속까지
늦출 수 있습니다. 어느 프레임에 그림이 있는지 타임라인에 바로 보입니다.

**영상 위에 바로 그립니다.** 연필, 화살표, 도형, 텍스트가 그린 프레임부터 다음 그림이 나올
때까지 유지됩니다. 화면 바깥에도 그릴 수 있습니다.

**그림을 위한 어니언 스킨.** 앞뒤 그림을 색으로 겹쳐 보면서 사이 그림을 그립니다.

**하나의 캔버스에서 비교합니다.** 영상 두 개나 네 개를 나란히 놓거나 보드에 모두 펼칠 수
있습니다. 한 장의 그림처럼 함께 확대하고 이어서 그립니다.

**원하는 포맷으로 내보냅니다.** MP4(H.264, H.265, AV1), ProRes, DNxHR, GIF, 이미지, 소리를
지원하며 주석과 프레임 번호를 함께 넣을 수 있습니다.

**온전히 내 것입니다.** Apache 2.0 라이선스이고 계정도 추적도 없습니다. 업데이트를 확인할
때와 요청한 영상을 받을 때만 인터넷에 연결합니다.

![영상 위에 궤적과 메모를 그린 CHARONOS 화면](docs/images/editor.webp)

| 러프와 완성본 비교 | 그리면서 보는 어니언 스킨 |
| --- | --- |
| ![완성된 장면과 연필 러프를 나란히 놓은 화면](docs/images/compare.webp) | ![앞 그림은 빨강, 뒤 그림은 파랑으로 보이는 여우 그림 세 장](docs/images/onion.webp) |
| **구도 격자** | **내보내기** |
| ![장면 위의 황금 나선](docs/images/grid.webp) | ![여러 포맷이 있는 내보내기 창](docs/images/export.webp) |

## 이런 분께 맞습니다

| 사용자 | CHARONOS로 할 수 있는 일 |
| --- | --- |
| **애니메이터** | 궤적, 간격, 타이밍을 프레임 단위로 확인 |
| **리드, 감독** | 고칠 프레임에 직접 그려서 영상으로 전달 |
| **학생** | 격자, 윤곽선, 프레임 차이로 레퍼런스 분석 |
| **2D 작가** | 어니언 스킨을 켜고 영상 위에 러프 작업 |

## 들어 있는 기능

| | |
| --- | --- |
| **재생** | 프레임 이동, 구간 반복, 0.25~2배속, 소리, 전체화면, 창 맨 위 고정 |
| **주석** | 연필, 펜, 형광펜, 지우개, 텍스트, 화살표, 직선, 사각형, 원, 드래그·올가미 선택, 실행 취소 |
| **메모** | 프레임마다 메모와 북마크 |
| **격자** | 3분할, 황금 나선, 원근, 안전 영역 등 12가지 |
| **분석** | 이전 프레임 겹쳐 보기, 프레임 차이, 윤곽선 |
| **내보내기** | 영상, GIF, PNG, JPEG, TIFF, WebP, WAV, FLAC, MP3, M4A, 플레이블라스트, FSR 1 업스케일 |
| **프로젝트** | 폴더, 자동 저장, 영상을 함께 담는 패키지 |
| **언어** | 한국어, English, 日本語, 简体中文 |

## 다운로드

**[최신 버전 받기](https://github.com/Baek121088/CHARONOS2/releases/latest)**

- **`CHARONOS-Setup.exe`**(권장): 설치하면서 언어와 처음 설정을 고릅니다.
- **`Charonos-Player-Windows-x64.zip`**: 설치 없이 압축을 풀고 `Charonos-Player.exe`를 실행합니다.

Windows 10 또는 11 64비트와 OpenGL 2.0 이상이 필요합니다.

> [!NOTE]
> CHARONOS 2는 아직 개발 중입니다. 거친 부분이 있을 수 있으니 작업물은 따로 백업해 두세요.
> 코드 서명이 없는 프로그램이라 실행할 때 Windows가 확인을 요청할 수 있습니다.

[CHARONOS 1](https://github.com/Baek121088/CHARONOS)을 쓰고 있었다면, 1의 개발은 끝났고 여기서
계속됩니다.

## 다섯 단계로 첫 리뷰

1. **Ctrl+O** – 영상을 열거나 창에 끌어다 놓습니다.
2. **← →** – 한 프레임씩 넘깁니다. 재생은 **Space**입니다.
3. **P** – 프레임 위에 그립니다. 화살표는 **A**, 텍스트는 **T**입니다.
4. **Shift+O** – 어니언 스킨을 켭니다.
5. **Ctrl+E** – 주석과 함께 내보냅니다.

모든 단축키는 설정(**Ctrl+,**)에서 바꿀 수 있습니다.

<details>
<summary>단축키 더 보기</summary>

| 키 | 동작 |
| --- | --- |
| Shift+← / Shift+→ | 여러 프레임 이동 |
| Home / End | 처음 / 끝 프레임 |
| Shift+R | 구간 반복 |
| , / . | 이전 / 다음 주석 |
| V, P, E, T, A, L, R, C | 선택, 연필, 지우개, 텍스트, 화살표, 직선, 사각형, 원 |
| H | 주석 보이기 / 숨기기 |
| K / N | 북마크 / 현재 프레임 메모 |
| F / Shift+F / F11 | 화면 맞추기 / 뷰어만 보기 / 전체화면 |
| Ctrl+Z / Ctrl+Y | 실행 취소 / 다시 실행 |

</details>

## 커뮤니티

- **[Discord](https://discord.gg/YERpe9RBXU)** – 질문, 아이디어, 작업 자랑
- **[YouTube](https://www.youtube.com/@BAEK_19nm)** – 영상
- **[Issues](https://github.com/Baek121088/CHARONOS2/issues)** – 버그 신고와 요청

## 직접 빌드하기

[Rust](https://rustup.rs)와 Visual Studio C++ 빌드 도구가 필요합니다.

```
cargo run --release --locked      # 실행
cargo test --release --locked     # 테스트
```

배포 파일은 [yt-dlp.exe](https://github.com/yt-dlp/yt-dlp/releases)를 이 폴더에 두고 만듭니다.

```
powershell -ExecutionPolicy Bypass -File build.ps1
```

## 라이선스

CHARONOS 2는 [Apache License 2.0](LICENSE)으로 공개된 무료 오픈소스입니다. 사용한 라이브러리와
글꼴은 [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)에 있습니다. 배포 파일에는 별도 프로그램인
yt-dlp가 들어 있으며 GPL-3.0 이상이 적용됩니다([yt-dlp-LICENSE.txt](yt-dlp-LICENSE.txt)).

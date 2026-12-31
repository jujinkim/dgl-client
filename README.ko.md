# DaGaLi

[English](README.md) · **한국어** · [日本語](README.ja.md)

**Reconnect less. Resume more.**

SSH 재접속과 tmux 세션 복귀는 DGL에 맡기고, 하던 작업을 이어 가세요.

DaGaLi(DGL)는 Android, macOS, Windows, Linux에서 SSH 연결과 tmux 세션을 관리하는 GUI 터미널입니다.
노트북에서 원격 빌드를 시작한 뒤 휴대폰에서 같은 tmux 세션을 열어 진행 상황을 확인할 수 있습니다.

**바이브**(실험)는 SSH 프로젝트와 데스크톱 Local 폴더의 작업을 한 화면에 모읍니다. 대화에서 에이전트에게 작업을 맡기고 도구 권한을 승인하거나 코드를 직접 편집하고 프로젝트 터미널을 열 수 있습니다. 큰 화면에서는 탭을 끌어 여러 대화나 코드와 작업 현황을 나란히 볼 수 있습니다. Git 변경에는 줄별로 의견을 남기고 격리 작업 단위로 적용합니다. 다른 기기에서 같은 호스트 계정으로 이어가세요. [설정과 사용법](docs/VIBE.md)

바이브는 사용자 동의를 받은 뒤 앱에 내장된 Rust 실행기를 설치합니다. macOS·Linux의 ARM64와 x86_64, Windows x64 호스트를 지원합니다. 설치·시작 검사와 공통 CLI 훅에 Python 3.9 이상이 필요합니다. 호스트에서 컴파일할 필요는 없습니다.

상단 프로젝트 메뉴에서 프로젝트를 전환하거나 호스트를 관리하세요. 넓은 화면에서 파일을 열면 중앙의 대화가 편집기 오른쪽으로 이동합니다. 마지막 파일을 닫으면 대화가 다시 넓어집니다. 왼쪽에서 파일·프로젝트·Git 변경을, 오른쪽에서 대화·작업 현황을 선택하세요. 같은 도구를 다시 누르면 접힙니다. 경계를 끌어 폭을 바꿀 수 있습니다. **에이전트 및 설정**에서 에이전트를 펼쳐 훅을 관리하고 **모델과 역할**에서 기본값을 지정하세요.

휴대폰 하단에는 **대화**, **파일**, **변경**, **터미널**, **더보기**가 있습니다. **더보기**에서 프로젝트, 작업 현황, 실행 로그, 설정, 전체 현황을 엽니다. 선택한 줄을 초안에 추가해도 편집기가 유지됩니다.

[웹사이트 · ddal.ggak.life](https://ddal.ggak.life) · [데스크톱 다운로드](#플랫폼과-배포-상태) · [사용 안내](docs/USAGE.md)

## 시작하기

1. 서버에서 SSH를 활성화하고 UTF-8 로케일을 설정한 뒤 tmux 3.3–3.7을 설치합니다. Windows OpenSSH 서버에는 psmux 3.4 이상을 설치하고 접속 계정의 `PATH`에 `psmux.exe`가 있는 폴더를 추가합니다.
2. DGL에서 **SSH 호스트 추가**를 선택합니다. 호스트, 포트, 사용자 이름을 입력하고 비밀번호나 개인키를 저장합니다.
3. 처음 연결할 때는 서버 콘솔 등 별도 경로로 SHA-256 호스트 키 지문을 확인합니다. 화면에 표시된 지문과 일치할 때만 키를 신뢰하세요.
4. 기존 tmux 세션을 선택하거나 **세션 만들기**를 누릅니다. 도구 모음에서 패널(pane)을 분할하거나 크기를 조절할 수 있습니다.

세션이 끝난 뒤에도 같은 이름과 시작 폴더로 다시 열려면 세션의 **…** 메뉴에서 **프리셋 등록**을 선택하세요.

데스크톱에서는 **호스트** 목록 맨 위의 **Local**을 선택하면 SSH 없이 내 컴퓨터의 세션을 열 수 있습니다. macOS와 Linux에서는 tmux를, Windows에서는 psmux를 사용합니다.

### 연결이 끊어졌을 때

앱과 연결 탭이 열려 있는 동안 네트워크 오류가 발생하면 DGL이 **최대 3회** 재접속을 시도합니다. 첫 시도는 즉시, 나머지는 1초 간격으로 진행합니다.
서버에 세션이 남아 있으면 다른 클라이언트에서 패널을 바꿨더라도 해당 세션의 현재 창과 활성 패널을 엽니다.

- 복구 중에는 입력을 차단하며 전송에 실패한 입력은 다시 보내지 않습니다.
- 세 번 모두 실패하면 **재접속 다시 시도**를, 재시도를 멈춘 상태라면 **새로고침 재시도**를 누르세요.
- 인증에 실패하거나 호스트 키가 바뀌면 자동 재시도를 멈춥니다. 다시 연결하기 전에 인증 정보나 새 지문을 확인하세요.
- **연결 종료**를 눌러도 서버의 tmux 작업은 계속됩니다. 세션, 창, 패널의 **삭제**를 확인하면 서버에서 해당 대상이 종료됩니다.

서버에 지원하는 버전의 tmux나 psmux가 없으면 일반 SSH 셸을 엽니다. 이 셸에서 실행한 프로세스는 연결이 끊어지면 종료될 수 있습니다.

## 주요 기능

- **호스트와 세션** — 여러 호스트를 관리하고 세션과 창을 만들거나 이름을 바꿉니다. 패널 배치를 바꾸면 다른 tmux 클라이언트에도 같은 배치가 보입니다.
- **작업 공간** — 데스크톱과 너비가 840dp 이상인 Android 창에서는 세션 탭을 그룹으로 나눠 배치합니다. 좁은 Android 창에서는 하단 탭으로 연결을 전환합니다.
- **모바일 입력** — 단축키 바와 볼륨 키 매크로를 설정하고, 여러 줄을 작성해 한 번에 보내거나 터미널을 길게 눌러 텍스트를 선택하고 복사합니다.
- **[파일 미리보기](docs/USAGE.md#터미널-링크와-파일-미리보기)** — 셸이나 AI 에이전트가 출력한 링크나 경로를 선택해 스크린샷과 Markdown 문서를 보거나 소스 코드의 특정 줄로 이동합니다.
- **[SFTP 파일 전송과 편집](docs/USAGE.md#sftp-파일-전송-experiment) (실험)** — 원격 폴더를 탐색하고 파일을 주고받으며 DGL에서 UTF-8 텍스트를 편집합니다. 데스크톱에서는 파일 관리자와 DGL 사이에 파일을 끌어다 놓거나 외부 편집기에서 저장한 변경 사항을 자동으로 업로드할 수 있습니다.
- **[AI 에이전트 CLI](docs/AGENT_STATUS.md)** — 활성 패널에서 CLI를 실행하고 포그라운드 에이전트의 상태와 알림을 확인합니다. 호스트별로 연동할 CLI를 선택하고 각 CLI의 상세 상태 수집을 켤 수 있습니다.
- **[설정 공유와 동기화](docs/CLOUD_SYNC.md)** — 호스트와 설정을 파일로 내보내고 가져옵니다. 파일 동기화는 실험 기능입니다. SSH 비밀번호, 개인키, 키 암호는 기기에만 저장됩니다.

**설정 → 일반 → 언어**에서 앱 언어를 영어, 한국어, 일본어 중 하나로 바꿀 수 있습니다.

## 플랫폼과 배포 상태

[v0.4.3.403 사전 릴리스](https://github.com/jujinkim/dgl-client/releases/tag/v0.4.3.403)에서 데스크톱용 파일과 SHA-256 체크섬을 받습니다.
소스 버전은 **0.5.4.462**입니다. 설치한 앱의 버전은 **설정 → 앱 정보**에서 확인합니다.

| 플랫폼 | 패키지와 설치 방법 | 검증 범위 |
|---|---|---|
| Android 14–16 | Android 14 이상용 APK(네 가지 ABI)와 AAB는 별도 Android 릴리스에서 빌드합니다. GitHub Release에서는 두 형식 모두 제외합니다. | 에뮬레이터 검사 기록이 있습니다. 실제 기기, 키보드, 네트워크 전환은 추가 확인이 필요합니다. |
| macOS Apple Silicon(ARM64) | ZIP을 풀고 `DaGaLi.app`을 실행합니다. 앱은 로컬 ad-hoc 서명만 했으며 공증받지 않았습니다. | 빌드, 단위 테스트, SSH/tmux 검사 기록이 있습니다. GUI와 Keychain은 실기 확인이 필요합니다. |
| Windows x64 | 미서명 포터블 ZIP을 풀고 `dgl-desktop.exe`를 실행합니다. Store 제출용 미서명 MSIX도 제공합니다. | Windows 네이티브 MSVC 빌드, DPAPI, GUI 실기 확인은 사용자가 담당합니다. Store 제출은 후속 작업입니다. |
| Linux x86_64 | Ubuntu 24.04 이상에서 DEB를 설치하거나 AppImage를 실행합니다. 두 형식 모두 시스템 그래픽 라이브러리를 사용합니다. | X11과 Wayland에서 실기 확인이 필요합니다. [Linux 안내](docs/LINUX.md) |
| iOS / iPadOS | 미지원 | 이 저장소에는 iOS 앱 소스나 Swift/Xcode 빌드 타깃이 없습니다. |

모든 플랫폼이 Rust 코어와 앱 ID `kim.jujin.dglc`를 공유합니다. Android는 Compose와 xterm.js를, 데스크톱은 GPUI와 `alacritty_terminal`을 사용합니다.
tmux Control Mode는 3.3–3.7을 지원하며 실제 서버에서 검사한 버전은 3.3a와 3.7c입니다.

## 빌드

[개발 안내](docs/DEVELOPMENT.md)에 따라 도구를 준비한 뒤 저장소 루트에서 플랫폼에 맞는 명령을 실행합니다.
패키징 스크립트는 Rustup, Python과 pip로 다섯 종류의 바이브 실행기를 빌드합니다. 첫 빌드에서 Zig와 cargo-zigbuild를 `.tools/`에 설치합니다. 여러 앱에서 같은 실행기를 쓰려면 신뢰하는 환경에서 `python3 scripts/build_vibe_runners.py`를 실행하고 출력 디렉터리의 절대 경로를 `DGL_VIBE_RUNNERS_DIR`에 지정합니다. 일반 Cargo 빌드는 빌드 머신용 실행기 한 개만 내장합니다.

### Android

JDK 17, Android SDK와 NDK, Rust를 준비하고 Debug APK를 빌드한 뒤 검증합니다.

```sh
./gradlew :androidApp:assembleDebug
python3 scripts/collect_rust_android.py
```

검사와 배포 스크립트는 Debug APK 원본 하나만 사용하며 복사본을 만들지 않습니다.
Google Play 내부 테스트 배포는 **Publish DGL internal test** 워크플로를 `main`에서 수동으로 실행합니다.
서명 키, 서비스 계정 시크릿, 최초 등록 절차는 [Google Play 설정 안내](docs/DEVELOPMENT.md#google-play-내부-테스트-수동-배포)를 따릅니다.

### macOS

Xcode와 Metal Toolchain을 설치한 뒤 앱을 패키징합니다.

```sh
python3 scripts/package_rust_mac.py
```

### Linux

Ubuntu 24.04 x86_64에서 DEB와 AppImage를 만듭니다. 필요한 패키지는 [Linux 빌드 환경](docs/LINUX.md)을 참고하세요.

```sh
python3 scripts/package_rust_linux.py
```

### Windows

`scripts/run_windows.cmd`로 빌드 메뉴를 열거나 PowerShell에서 다음 명령으로 포터블 ZIP을 만듭니다.

```powershell
.\scripts\build_windows.ps1
```

테스트는 `-Test`, Store MSIX 추가 생성은 `-Msix`로 선택합니다.
메뉴 1번과 3번은 빌드와 선택한 테스트가 성공하면 실행 중인 로컬 Release 앱을 종료하고 새 버전으로 교체해 실행합니다.
필수 도구와 수동 CI 절차는 [Windows 안내](docs/WINDOWS.md)를 참고하세요.

### 빌드 결과물 경로

| 산출물 | 경로 |
|---|---|
| Android Debug APK | `androidApp/build/outputs/apk/debug/androidApp-debug.apk` |
| Android Release AAB | `androidApp/build/outputs/bundle/release/androidApp-release.aab` |
| macOS | `artifacts/rust-candidate/mac/DaGaLi.app` |
| Linux DEB | `artifacts/rust-candidate/linux/dagali_<version>_amd64.deb` |
| Linux AppImage | `artifacts/rust-candidate/linux/DaGaLi-<version>-x86_64.AppImage` |
| Windows ZIP | `artifacts/rust-candidate/windows/dgl-rust-windows-x64.zip` |

앱 아이콘은 Android 적응형·단색 아이콘, macOS ICNS, Windows 실행 파일 리소스, Linux DEB·AppImage용 PNG로 포함됩니다.
원본과 재생성 절차는 [앱 아이콘 안내](assets/app-icon/README.md)에 있습니다. 일반 빌드에는 변환 도구가 필요하지 않습니다.

## 문서

- [문서 목록](docs/README.md) · [사용 안내](docs/USAGE.md) · [개발 안내](docs/DEVELOPMENT.md)
- [현재 구조](docs/ARCHITECTURE.md) · [스크립트 안내](scripts/README.md)
- [검증 범위](docs/VALIDATION.md) · [남은 작업](TASKS.md) · [보안](docs/SECURITY.md)
- [과거 결정과 작업 요약](docs/HISTORY.md)

## 라이선스

DGL 자체 코드는 [Apache License 2.0](LICENSE)으로 배포합니다. 제3자 구성 요소의 라이선스는 [제3자 고지](THIRD_PARTY_NOTICES.md)를 따릅니다.

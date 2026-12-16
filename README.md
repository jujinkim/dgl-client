# DaGaLi

**Reconnect less. Resume more.**

Let DGL handle SSH reconnection and tmux reattachment, so you can pick up where you left off.

[Website · ddal.ggak.life](https://ddal.ggak.life)

DaGaLi(DGL)는 Android·macOS·Windows·Linux에서 사용하는 GUI 터미널입니다.
SSH 연결이 끊기면 다시 접속해 서버에 남아 있는 tmux 세션의 현재 창과 pane을 엽니다.
원격 서버에는 표준 SSH와 tmux만 있으면 됩니다.

## 주요 기능

- **호스트와 세션** — 비밀번호·개인키로 여러 호스트에 접속하고 세션·창을 만들거나 이름을 바꿉니다. pane을 분할하거나 크기를 바꾸면 다른 tmux 클라이언트에도 같은 배치가 보입니다.
- **작업 공간** — 데스크톱과 840dp 이상 Android 창에서 여러 세션 탭을 그룹으로 나눠 배치합니다. 좁은 Android 창에서는 하단 탭으로 연결을 전환합니다.
- **모바일 입력** — 단축키 바와 볼륨 키 매크로를 설정하고, 여러 줄을 작성해 전송하거나 터미널을 길게 눌러 텍스트를 선택·복사합니다.
- **터미널에서 결과 보기** — AI 에이전트나 셸이 출력한 링크와 파일 경로를 선택해 스크린샷, Markdown 문서, 소스 코드를 미리 봅니다. [링크와 파일 미리보기](docs/USAGE.md#터미널-링크와-파일-미리보기)
- **SFTP 파일 전송과 편집 (실험)** — 원격 폴더를 탐색하고 파일을 양방향으로 전송합니다. 데스크톱과 Android에서 UTF-8 텍스트를 앱 안에서 편집하고 서버에 저장할 수 있습니다. 데스크톱은 파일 관리자와 끌어 놓기, 외부 앱에서 저장한 사본의 자동 업로드도 지원합니다. [SFTP 사용 안내](docs/USAGE.md#sftp-파일-전송-experiment)
- **에이전트 CLI** — 활성 pane에서 CLI를 실행하고 포그라운드 에이전트의 상태와 알림을 확인합니다. 호스트에서 연동할 CLI를 고르고 각 CLI의 상세 상태 수집을 켤 수 있습니다. [에이전트 상태](docs/AGENT_STATUS.md)
- **설정 공유** — 호스트와 설정을 파일로 내보내고 가져올 수 있습니다. 파일 동기화는 실험 기능입니다. [내보내기와 동기화](docs/CLOUD_SYNC.md)

## 시작하기

1. 서버에 SSH와 tmux를 준비하고 앱에 호스트·사용자·인증 정보를 저장합니다.
2. 처음 연결할 때 서버의 SHA-256 호스트키 지문을 독립적으로 확인합니다.
3. 기존 tmux 세션을 선택하거나 새로 만들고 창·pane을 GUI로 조작합니다. 세션의 **…**에서 프리셋을 등록하면 종료 후에도 같은 이름과 시작 폴더로 다시 열 수 있습니다.
4. 연결이 끊기면 자동 복구를 기다리거나 `새로고침 재시도`를 누릅니다.

앱과 연결 탭이 열려 있는 동안 네트워크 오류는 **최대 3회** 자동 재시도합니다. 첫 시도는 즉시, 나머지는 1초 간격입니다.
인증 실패나 호스트키 변경은 직접 확인해야 합니다. 복구 중 입력은 차단하며 실패한 입력을 재전송하지 않습니다.
`연결 종료`를 눌러도 서버의 tmux 작업은 계속됩니다. `삭제`를 확인하면 해당 원격 대상이 종료됩니다.
지원하는 tmux가 없는 서버에서는 일반 SSH 셸을 엽니다.

데스크톱에서 내 컴퓨터의 세션을 열려면 호스트 목록 맨 위의 **Local**을 선택하세요. macOS·Linux는 tmux, Windows는 psmux를 사용합니다. Windows OpenSSH 원격 호스트에서도 psmux를 감지합니다. [사용 안내](docs/USAGE.md)

## 플랫폼과 배포 상태

소스 버전은 **0.4.2.402**입니다. 설치한 앱의 버전은 **설정 → 앱 정보**에서 확인합니다.

[v0.4.2.402 사전 릴리스](https://github.com/jujinkim/dgl-client/releases/tag/v0.4.2.402)에서 데스크톱용 파일과 SHA-256 체크섬을 받습니다.

- Android 14 이상용 APK와 AAB는 별도 Android 릴리스에서 빌드합니다. GitHub Release에서는 APK와 AAB의 빌드와 첨부를 생략합니다.
- macOS Apple Silicon과 Windows x64는 ZIP을 풀어 실행합니다. Windows Store 제출용 미서명 MSIX도 제공합니다.
- Linux x86_64는 Ubuntu용 DEB와 AppImage 중 하나를 선택합니다.

| 플랫폼 | 구현·산출물 | 확인 범위 |
|---|---|---|
| Android 14–16 | Rust + Compose/xterm.js, 네 ABI APK | 에뮬레이터 검사 기록 있음. 실제 기기·키보드·네트워크 전환 인수는 남음 |
| macOS ARM64 | Rust + GPUI/alacritty_terminal, 로컬 ad-hoc `.app` | 빌드·단위·SSH/tmux 검사. 실제 GUI·Keychain 인수는 남음 |
| Windows x64 | Rust + GPUI/alacritty_terminal, MSVC 빌드·미서명 포터블 ZIP(우선)·선택적 Store MSIX·수동 CI | 네이티브 빌드·DPAPI·GUI 확인은 사용자 담당. Store 제출은 후속 |
| Linux x86_64 | Rust + GPUI, Ubuntu 24.04 이상·X11/Wayland | DEB로 설치하거나 AppImage로 실행. 두 형식 모두 호스트의 그래픽 라이브러리를 사용합니다. [설치·검증 범위](docs/LINUX.md) |
| iOS/iPadOS | 미구현 | 이 저장소에 앱 소스·Swift/Xcode 빌드 타깃 없음 |

플랫폼 공통 앱 ID는 `kim.jujin.dglc`입니다. tmux Control Mode는 3.3–3.7을 지원하며 실제 서버 검사 기록은 3.3a·3.7c입니다.

## 빌드

필수 도구·환경 설정·검사 명령은 [개발 안내](docs/DEVELOPMENT.md)에 있습니다.

```sh
# Android (JDK 17, Android SDK/NDK, Rust 필요)
./gradlew :androidApp:assembleDebug
python3 scripts/collect_rust_android.py

# macOS (Xcode + Metal Toolchain 필요)
python3 scripts/package_rust_mac.py
```

Windows는 `scripts/run_windows.cmd`에서 빌드 메뉴를 열거나 PowerShell에서 `.\scripts\build_windows.ps1`로 포터블 ZIP을 만듭니다.
메뉴 1·3은 빌드와 선택한 테스트가 성공하면 실행 중인 로컬 Release EXE를 종료하고 새 버전으로 교체해 실행합니다.
테스트는 `-Test`, Store MSIX 추가 생성은 `-Msix`로 선택합니다. [Windows 안내](docs/WINDOWS.md)

Linux DEB와 AppImage는 Ubuntu 24.04 x86_64에서 `python3 scripts/package_rust_linux.py`로 만듭니다. [Linux 빌드 환경](docs/LINUX.md)

| 산출물 | 경로 |
|---|---|
| Android Debug | `androidApp/build/outputs/apk/debug/androidApp-debug.apk` |
| Android Release AAB | `androidApp/build/outputs/bundle/release/androidApp-release.aab` |
| macOS | `artifacts/rust-candidate/mac/DaGaLi.app` |
| Linux DEB | `artifacts/rust-candidate/linux/dagali_<version>_amd64.deb` |
| Linux AppImage | `artifacts/rust-candidate/linux/DaGaLi-<version>-x86_64.AppImage` |
| Windows ZIP | `artifacts/rust-candidate/windows/dgl-rust-windows-x64.zip` |

Android Debug APK는 위 원본 하나만 사용하며 검사·배포 스크립트도 별도 복사본을 만들지 않습니다.
Google Play 내부 테스트 배포는 **Publish DGL internal test** workflow를 `main`에서 수동 실행합니다.
서명 키·서비스 계정 secrets와 최초 등록 절차는 [개발 안내](docs/DEVELOPMENT.md#google-play-내부-테스트-수동-배포)를 따릅니다.

앱 아이콘은 Android adaptive·단색, macOS ICNS, Windows 실행 파일 리소스, Linux DEB·AppImage PNG로 포함됩니다.
원본과 재생성 절차는 [앱 아이콘 안내](assets/app-icon/README.md)에 있습니다. 일반 빌드는 변환 도구를 요구하지 않습니다.

## 문서

- [문서 목록](docs/README.md) · [사용 안내](docs/USAGE.md) · [개발 안내](docs/DEVELOPMENT.md)
- [현재 구조](docs/ARCHITECTURE.md) · [스크립트 안내](scripts/README.md)
- [검증 범위](docs/VALIDATION.md) · [남은 작업](TASKS.md) · [보안](docs/SECURITY.md)
- [과거 결정·작업 요약](docs/HISTORY.md) · [제3자 고지](THIRD_PARTY_NOTICES.md)

## 라이선스

DGL 자체 코드는 [Apache License 2.0](LICENSE)으로 배포합니다. 제3자 구성 요소의 라이선스는 [제3자 고지](THIRD_PARTY_NOTICES.md)를 따릅니다.

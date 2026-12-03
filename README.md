# DaGaLi

**Reconnect less. Resume more.**

Let DaGaLi handle SSH reconnection and tmux reattachment, so you can pick up where you left off.

[Website · ddal.ggak.life](https://ddal.ggak.life)

DaGaLi는 SSH 호스트 관리와 tmux 세션 조회·조작·재접속을 하나로 묶은 GUI 터미널 클라이언트입니다.
네트워크 설정을 바꾸거나 연결이 끊길 때마다 SSH에 다시 접속하고 `tmux attach -t`를
입력하던 번거로움을 줄입니다. 서버에 남아 있는 tmux 세션으로 돌아가 하던 작업을 이어갑니다.
별도 원격 데몬 없이 표준 SSH와 tmux를 사용합니다.

## 주요 기능

- **호스트 관리:** 별칭·즐겨찾기·최근 접속, 비밀번호·개인키 인증, 여러 독립 연결.
- **연결 복구:** 네트워크 단절 시 자동 재접속, 수동 재시도·정지, 기존 tmux 세션 재연결.
- **tmux GUI:** 세션·창 목록, 생성·이름 변경·삭제, pane 분할·선택·크기 조절.
  선택 창의 보이는 pane 전체를 서버의 실제 배치대로 표시하고 일반 SSH 클라이언트와 동기화합니다.
- **데스크톱 작업 공간:** 연결 시작 순서·호스트 드래그 정렬 저장, 호스트·세션별 탭 재사용, 중첩 화면 분할·탭 이동·그룹 배치 저장.
- **Android 대화면:** 840dp 이상에서 탐색기·세션 탭·중첩 화면 분할, 탭 이동과 배치 저장. 좁은 창에서는 활성 터미널 아래 가로 탭으로 모든 열린 연결을 전환·닫습니다.
- **모바일 입력:** xterm.js 터미널, 사용자 단축키 바, 여러 줄 텍스트 작성, 길게 눌러 텍스트 선택·복사, 볼륨 키 매크로.
- **선택 기능:** 호스트·설정 내보내기·가져오기와 파일 동기화(experiment), CLI 실행 메뉴, 에이전트 상태·알림(계정·사용량·컨텍스트·모델 요약 포함), 에이전트 CLI용 tmux 스크롤 보정.

데스크톱 Hosts 맨 위의 **Local**은 SSH 인증 없이 현재 사용자의 tmux(macOS·Linux) 또는
psmux(Windows) 세션을 엽니다. Windows OpenSSH 원격 호스트에서도 psmux를 감지합니다. 앱 시작 시 자동 연결·생성하지 않으며 세션이 없으면 생성 화면을 사용합니다.
Local은 이름 변경·삭제·정렬·호스트 동기화 대상에 포함되지 않습니다. 설치되지 않은 도구는 명령 복사·
공식 설치 안내·다시 확인 화면에서 준비합니다. 앱은 설치를 자동 실행하지 않습니다.

## 시작하기

1. 서버에 SSH와 tmux를 준비하고 앱에 호스트·사용자·인증 정보를 저장합니다.
2. 처음 연결할 때 서버의 SHA-256 호스트키 지문을 독립적으로 확인합니다.
3. 기존 tmux 세션을 선택하거나 새로 만들고 창·pane을 GUI로 조작합니다.
4. 연결이 끊기면 자동 복구를 기다리거나 `새로고침 재시도`를 누릅니다.

네트워크 오류는 **첫 시도 즉시, 이후 각각 1초 간격으로 최대 3회** 자동 재시도합니다.
인증 실패·호스트키 변경은 자동 재시도하지 않으며, 복구 중 입력은 차단하고 실패한 입력을 재전송하지 않습니다.
`연결 종료`는 SSH와 tmux 클라이언트만 닫고, `삭제`는 확인 후 원격 대상을 종료합니다.
tmux가 없거나 지원 버전이 아니면 일반 SSH 셸로 연결됩니다.
앱과 연결 탭이 유지되고 서버의 tmux 세션이 남아 있어야 작업을 이어갈 수 있습니다.

Android 백그라운드 연결 유지, 앱 재실행 시 복원 범위, 일반 셸의 제약 등 자세한 조작은 [사용 안내](docs/USAGE.md),
pane 동기화 계약은 [tmux 창 동기화](docs/TMUX_WINDOW_SYNC.md)를 참고하세요.

연결 탭을 터미널과 **SFTP** 사이에서 전환해 원격 폴더를 탐색하고 일반 파일을 양방향으로 복사하며, 새 폴더 만들기·이름 변경과 확인 후 삭제를 할 수 있습니다. [SFTP 사용 안내](docs/USAGE.md#sftp-파일-전송-experiment)

## 플랫폼과 배포 상태

현재 버전은 **0.2.12 개발용 후보**입니다. 아래 빌드 경로와 실기 검증 범위를 구분합니다.
데스크톱 사전 릴리스는 [GitHub v0.2.12](https://github.com/jujinkim/dgl-client/releases/tag/v0.2.12)에서 받습니다
(macOS ARM64 ZIP·Windows x64 ZIP·Linux x86_64 AppImage, `SHA256SUMS`). Android는 포함하지 않고 별도로 배포합니다.
두 플랫폼의 **설정 → 앱 정보**에서 버전·앱 사이트·GitHub 저장소를 확인합니다.
데스크톱 타이틀바에는 `DaGaLi v0.2.12 - <선택된 탭 제목>`을 표시합니다.

| 플랫폼 | 구현·산출물 | 확인 범위 |
|---|---|---|
| Android 14–16 | Rust + Compose/xterm.js, 네 ABI APK | 에뮬레이터 검사 기록 있음. 실제 기기·키보드·네트워크 전환 인수는 남음 |
| macOS ARM64 | Rust + GPUI/alacritty_terminal, 로컬 ad-hoc `.app` | 빌드·단위·SSH/tmux 검사. 실제 GUI·Keychain 인수는 남음 |
| Windows x64 | Rust + GPUI/alacritty_terminal, MSVC 빌드·미서명 포터블 ZIP(우선)·선택적 Store MSIX·수동 CI | 네이티브 빌드·DPAPI·GUI 확인은 사용자 담당. Store 제출은 후속 |
| Linux x86_64 | Rust + GPUI, Ubuntu 24.04 이상·X11/Wayland·AppImage | Ubuntu 24.04 CI에서 네이티브 빌드·단위·격리 Local 검사와 AppImage 생성·추출 검사 통과. GUI 실행·실기 인수는 남음([Linux 안내](docs/LINUX.md)) |
| iOS/iPadOS | 미구현 | 이 저장소에 앱 소스·Swift/Xcode 빌드 타깃 없음 |

앱 ID는 Android applicationId / macOS 번들 ID / Windows AUMID / Linux desktop entry 모두 `kim.jujin.dglc`입니다.
Kotlin 제품·테스트의 패키지와 소스 경로도 `kim.jujin.dglc`로 통일합니다.
tmux Control Mode 지원 범위는 3.3–3.7이며 실제 서버 검사 기록은 3.3a·3.7c입니다.
공개 배포용 서명·공증과 전체 플랫폼 인수는 완료되지 않았습니다. Windows는 미서명 포터블 ZIP을 먼저 배포하고, 후속 Store MSIX는 Microsoft Store가 서명합니다([Windows 안내](docs/WINDOWS.md)).

## 빌드

필수 도구·환경 설정·검사 명령은 [개발 안내](docs/DEVELOPMENT.md)에 있습니다.

```sh
# Android (JDK 17, Android SDK/NDK, Rust 필요)
./gradlew :androidApp:assembleDebug
python3 scripts/collect_rust_android.py

# macOS (Xcode + Metal Toolchain 필요)
python3 scripts/package_rust_mac.py
```

Windows는 `scripts/run_windows.cmd`를 더블클릭하거나 PowerShell에서 실행합니다.
기본 빌드는 테스트를 실행하지 않으며 `-Test`로 선택합니다. [Windows 안내](docs/WINDOWS.md)를 따르세요.

| 산출물 | 경로 |
|---|---|
| Android Debug | `androidApp/build/outputs/apk/debug/androidApp-debug.apk` |
| Android Release AAB | `androidApp/build/outputs/bundle/release/androidApp-release.aab` |
| macOS | `artifacts/rust-candidate/mac/DaGaLi.app` |
| Linux AppImage | `artifacts/rust-candidate/linux/DaGaLi-<version>-x86_64.AppImage` |
| Windows ZIP | `artifacts/rust-candidate/windows/dgl-rust-windows-x64.zip` |

Android Debug APK는 위 원본 하나만 사용하며 검사·배포 스크립트도 별도 복사본을 만들지 않습니다.
Google Play 내부 테스트 배포는 **Publish DGL internal test** workflow를 `main`에서 수동 실행합니다.
서명 키·서비스 계정 secrets와 최초 등록 절차는 [개발 안내](docs/DEVELOPMENT.md#google-play-내부-테스트-수동-배포)를 따릅니다.

앱 아이콘은 Android adaptive·단색, macOS ICNS, Windows 실행 파일 리소스, Linux AppImage PNG로 포함됩니다.
원본과 재생성 절차는 [앱 아이콘 안내](assets/app-icon/README.md)에 있습니다. 일반 빌드는 변환 도구를 요구하지 않습니다.

## 문서

- [문서 목록](docs/README.md) · [사용 안내](docs/USAGE.md) · [개발 안내](docs/DEVELOPMENT.md)
- [현재 구조](docs/ARCHITECTURE.md) · [스크립트 안내](scripts/README.md)
- [검증 범위](docs/VALIDATION.md) · [남은 작업](TASKS.md) · [보안](docs/SECURITY.md)
- [과거 결정·작업 요약](docs/HISTORY.md) · [제3자 고지](THIRD_PARTY_NOTICES.md)

## 라이선스

DGL 자체 코드는 [Apache License 2.0](LICENSE)으로 배포합니다. 제3자 구성 요소의 라이선스는 [제3자 고지](THIRD_PARTY_NOTICES.md)를 따릅니다.

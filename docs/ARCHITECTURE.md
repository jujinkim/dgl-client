# 현재 아키텍처

DGL은 공통 Rust SSH/tmux 코어에 Android와 데스크톱 UI를 연결합니다.
Android는 Compose + WebView/xterm.js, macOS·Windows·Linux는 GPUI + alacritty_terminal을 사용합니다.
iOS/iPadOS 앱·Swift/Xcode 타깃은 이 저장소에 없으며 연결 수명·IME 동작도 구현되어 있지 않습니다.
이전 JVM 앱은 실행·배포하지 않으며 일부 Kotlin/JVM 구현은 회귀 검사와 격리 SSH fixture에만 남아 있습니다.

| 경로 | 역할 |
|---|---|
| `crates/dgl-core` | 호스트·설정·입력 모델, russh·Local 연결, tmux/psmux 파서·관리·복구, 출력 예산, 스크롤 보조, SFTP 파일 전송, 설정 동기화·에이전트 관측, UI 문구 |
| `crates/dgl-core/src/vibe.rs` · `src/vibe/{model,request}.rs` | 연결별 스냅샷 구독, 메시지·diff 구성, 요청 범위·세대·승인 리비전 검증 |
| `desktop/src/vibe.rs` · `desktop/src/vibe/` | GPUI 프로젝트 탐색, 연결 집계, 대화와 편집 버퍼, 작업·검토·터미널 패널 |
| `app/src/jvmSharedMain`의 `ui/Vibe*.kt` | UniFFI 스냅샷을 표시하는 Compose 화면과 AppModel 수명의 메모리 상태 |
| `crates/dgl-vibe` | Rust 호스트 실행기. 계정별 프로젝트 DB, tmux·psmux 관리자, 작업별 프로세스, CLI 프로토콜과 파일·Git 검토 |
| `crates/dgl-core/build.rs` · `agent/vibe.py` | 플랫폼별 실행기 압축·내장, 접속 시 호스트 식별·무결성 검사와 동의한 실행기 설치·시작 |
| `crates/dgl-uniffi` | 연결 상태·명령·바이트 출력, SFTP 탐색·전송과 Android 문서 제공자 콜백의 UniFFI 경계 |
| `coreBindings` | 생성 Kotlin 바인딩, Android 네이티브 라이브러리·Rust 의존성 고지 |
| `mobileUi` | Rust 연결·알림·파일 동기화 어댑터, SFTP와 Android 문서 선택기 간 연결 |
| `app` | 공통 Kotlin 모델·Compose 화면·Android 터미널 컴포넌트, JVM 참조 테스트 |
| `androidApp` | Android 진입점·Manifest·계측 검사 |
| `desktop` | GPUI 창·탭 그룹·입력·터미널·OS 보호 저장·알림(macOS·Windows·Linux) |
| `web` | Android 터미널 assets용 xterm.js 복사 도구와 브리지 단위 검사. 랜딩 웹사이트 소스가 아님 |
| `locales` | UI 문구 원본(`en`·`ko`·`ja`). `scripts/generate_locales.py`가 Rust `i18n_catalog.rs`·Kotlin `UiCatalog.kt`를 생성 |
| `fixtures` | Rust/Kotlin 공통 계약·표시·에이전트 훅 fixture |
| `assets` | 앱·UI 아이콘 원본과 생성 안내 |
| `scripts` · `.github/workflows` | 빌드·검사·배포 도구와 수동 CI |
| `licenses` · `security` | 제3자 고지·해시 자료, 의존성 및 lint 검토 내역 |

## 연결과 세션

연결마다 독립 transport와 명령 actor를 둡니다. Android는 기존 SSH 경로를 사용합니다.
데스크톱은 SSH 또는 Local을 선택하며 `Connection::start_local`은 argv로 실행한 로컬 control client를
SSH 채널과 같은 입출력 인터페이스로 감쌉니다(`dgl_core::transport`). Local은 기기에서 직접 실행하며
세션을 전환할 때 control client의 표준 입력을 먼저 닫아 자식 프로세스가 종료되도록 합니다.
최근 대상은 메모리에 즉시 반영하고 마지막 변경 250ms 뒤나 앱 종료 시 저장합니다. Local은 기기 전용 `local-session.json`에 기록합니다.
Windows psmux 어댑터는 -CC 시작 프레임, 명시적 세션, 세션별 window/pane ID 범위, 기본 화면 캡처와
흐름 제어 차이를 처리하며 POSIX SSH helper는 실행하지 않습니다. tmux Control Mode로 목록·배치를 읽고
형식화된 명령으로 조작합니다. 원격 상태의 기준은 tmux이며 앱 종료가 원격 세션 삭제를 뜻하지 않습니다.
지원 tmux가 없으면 일반 SSH PTY로 전환하고 세션 보존의 차이를 안내합니다.
데스크톱에서 호스트를 펼쳐 조회한 연결은 접속 정보·신뢰 지문과 목록의 연결 세대가 유효하면 첫 세션 탭으로 넘깁니다.
한 탭에서 선택을 처리하는 동안 추가로 클릭한 창·pane은 마지막 대상만 남깁니다. 연결 세대가 바뀌면 대기 중인 선택을 버립니다.
SFTP 탐색기는 터미널과 별도의 SSH 연결을 사용합니다. 데스크톱에서는 독립된 탭이고 Android에서는 연결 탭 안에서 터미널과 전환합니다. 어느 쪽이든 터미널로 돌아가도 실행 중인 전송은 계속됩니다. 파일 작업은 `dgl_core::sftp`, 플랫폼의 파일 선택·드래그와 Android 문서 URI 처리는 UI 어댑터가 맡습니다.

내장 편집기에서 데스크톱은 GPUI 입력 필드, Android는 Compose 입력 필드와 UniFFI의 `NativeTextDocument`를 사용합니다. SFTP 탭이 편집 상태를 보관합니다. 코어의 `TextDocument`는 원래 탐색기와 경로, UTF-8 형식과 마지막 저장본을 유지합니다. 최대 256 KB의 읽기·저장은 전송 목록의 덮어쓰기 확인을 기다리지 않습니다. 저장이 성공해야 새 문서로 교체합니다.

데스크톱의 **외부 앱으로 열기**는 사용자가 확인한 파일 크기를 전송 전에 다시 확인하고, 전송 중에도 크기가 바뀌면 중단합니다. 탐색기는 전송 목록과 별도로 임시 사본의 경로를 추적합니다. 저장된 내용이 바뀌면 스냅샷을 전송 대기열에 넣고 처음 연 연결과 경로에만 씁니다. 연결 종료 시 업로드하지 못한 사본은 보존합니다. 내장 편집기와 외부 앱 모두 교체 직전 서버 파일의 SHA-256을 마지막으로 동기화한 내용과 비교합니다.

전송 목록은 저장이 완료된 로컬 파일명으로 열기 경로를 구성합니다. Windows 드래그는 GPUI의 렌더링이 끝난 뒤 UI 스레드에서 시작합니다. OLE 드롭 대상은 파일 경로와 대상 패널·폴더만 대기열에 넣고, 앱이 다음 갱신 때 해당 대상을 다시 확인합니다.

같은 세션의 외부 클라이언트와 창·활성 pane 선택을 공유합니다. 선택 창의 모든 보이는 pane을
서버 좌표·열/행으로 표시하며, 입력 포커스 세대와 pane별 출력 세대를 분리합니다.
연결 복구는 서버 상태를 다시 읽고 화면을 복원한 후 입력을 허용합니다.
[코어 계약](CORE_API.md), [창 동기화](TMUX_WINDOW_SYNC.md), [복원 ADR](decisions/002-terminal-restoration.md)에 상세 규칙이 있습니다.

마우스 추적이 없는 대체 화면의 휠·드래그는 `dgl_core::scroll`의 `ScrollAssist`(기기 로컬 `terminalScrollAssist`, 기본 `auto`)와
`PageScroll`이 PageUp/PageDown으로 바꿉니다. 데스크톱은 이 모듈을 직접 쓰고, Android `terminal.js`는 같은 규칙을 JavaScript로 따릅니다.

## 저장과 플랫폼 경계

Android Keystore, macOS Keychain, Windows CURRENT_USER DPAPI, Linux Secret Service를 플랫폼 어댑터로 제공합니다.
보호 저장 실패를 오류로 표시합니다. Linux의 키링 환경과 DEB·AppImage 패키징은 [Linux 안내](LINUX.md)에 있습니다.
앱 ID와 Kotlin 제품·테스트 패키지의 루트는 `kim.jujin.dglc`입니다.
소스 경로·import·계측 실행명·검증기·생성 번역 목록도 같은 패키지를 사용합니다.
모듈 리소스 namespace는 `.shared`·`.mobile`·`.bindings` 접미사를 둡니다. UniFFI 생성 패키지는 `uniffi.dgl_core`입니다.
기존 Keystore 키 별칭·Keychain 서비스·DPAPI entropy의 예전 식별자는 암호화 데이터 호환성을 위해 유지합니다.
이 저장 식별자를 패키지와 함께 바꾸면 업데이트 후 저장된 자격 증명을 읽지 못합니다.

Android는 `noBackupFilesDir/rust-candidate-v1`, 데스크톱은
`desktop/src/platform.rs`가 정한 후보 디렉터리를 사용합니다. 이전 앱의 데이터는 자동 이전하지 않습니다.
`workspace-layout.json`은 각 기기의 그룹 구조·비율만 저장하고 재실행 시 연결은 비워 둡니다.
`host-order.json`은 데스크톱 호스트 ID 순서·연결 시작 구간·수동 배치 여부만 기기에 저장하며 동기화하지 않습니다.
`window.json`은 데스크톱 창모드 크기만 기기에 저장하며 동기화하지 않습니다.
동기화 허용 필드와 민감정보 제외는 [CLOUD_SYNC.md](CLOUD_SYNC.md)를 따릅니다.

## 참조 코드와 생성 파일

`app/src/referenceTest`는 JVM 테스트·Android 테스트 APK에서만 컴파일합니다.
SSHJ/Bouncy Castle 연결 엔진과 이 엔진의 tmux 명령 문자열(`TmuxWire`)·control mode 파서는 제품 APK에 포함하지 않습니다.
제품의 `TmuxCommand`는 Rust 코어에 넘길 조작 요청만 만듭니다. JediTerm은 JVM 렌더링 회귀 검사에만 사용합니다.
Rust APK 수집기는 네 ABI와 필수 Rust 클래스를 확인하고 이전 엔진이 제품 DEX에 있으면 실패합니다.

`coreBindings/src/main/kotlin/uniffi`, `coreBindings/src/main/jniLibs`와 빌드 출력은 생성물입니다.
Android 터미널 브리지(`terminal.js`·`style.css`·`index.html`)는 `app/src/androidMain/assets/terminal`에서 편집합니다.
`web/terminal.test.mjs`는 커밋된 브리지를 검사하고, `web/bundle.mjs`는 npm 패키지에서 xterm.js와 고지를 복사합니다.

## 플랫폼별 연결 수명

Android의 `DglApplication`이 `AppModel`/Rust 연결을 소유하고 Activity와 `ConnectionService`가 공유합니다.
`specialUse` 포어그라운드 서비스는 사용자 시작 SSH 유지 용도를 명시하며 `START_NOT_STICKY`로 실행합니다.
홈 이동·잠금 중 통신에 partial wake lock을 사용하고, 10분 제한을 유지 수명 안에서 5분마다 갱신합니다.
설정 중단·연결 종료·재시도 소진·서비스 파괴·최근 앱 제거 시 wake lock과 갱신 작업을 해제합니다.
`MainActivity.onStart/onStop`의 실제 표시 전환을 프로세스 런타임에서 판정해 각 연결에 `checkConnection`을 전달합니다.
회전은 표시 상태를 유지합니다. 중복 검사는 합치고 검사·접속 중에는 중복 시작하지 않습니다.
포커스·IME 변경은 검사 계기가 아닙니다. 기존 SSH 연결에서 keepalive 응답을 최대 3초 기다리며,
터미널 명령·출력 역압력과 독립적으로 실패를 판정합니다. 정상 응답 후 actor는 목록·대상을 확인하고
변경·일시정지된 pane만 캡처합니다. 새 WebView 구독·실제 재접속에는 전체 캡처를 유지합니다.
Rust `checking`을 Android 어댑터가 검사 제출 직후 동기적으로 반영합니다. 입력 차단·오래된 입력 취소와 함께
첫 복귀 화면에 45% dim·`연결 확인 중…`을 표시하며, 정상 확인 완료 후 즉시 해제합니다.
실제 재접속·출력 구독 실패에는 이전 화면·45% dim을 유지하고, 현재 구독/복구 주기/세대의 모든 pane이
렌더링 완료를 알려야 입력과 dim을 해제합니다. 일반 SSH도 새 셸의 초기 렌더링을 기다립니다.
렌더링 timeout은 의도적인 coroutine 취소와 구분하고 종료된 작업은 출력 구독을 해제합니다.
구독 교체·연결 교체는 이전 렌더러 작업의 정리 완료를 기다리며, ACK·정리는 소유 구독과 연결 세대를 검사합니다.
tmux 출력 오류 뒤 복귀는 SSH를 유지하고 구독·스냅샷만 한 번 자동 복원합니다. 실패하면 수동 재시도를 제공하며
일반 셸에는 이 방식을 적용하지 않습니다. Debug의 `DglResume` 로그에는 단조 시각·구독/세대·검사·화면 ACK·입력 허용만 기록합니다.
유지 설정을 끄면 `ConnectionLifetime`이 각 어댑터의 `suspendForBackground()`를 호출합니다.
`BackgroundResume`은 자동 중지한 연결의 직전 세션·pane을 메모리에만 보관하고 `onResume()`에서 한 번 소비합니다.
사용자 종료·탭 닫기·재시도 정지·task 제거는 예약을 취소하며 인증/호스트키 실패·삭제된 세션은 예약하지 않습니다.
백그라운드 자동 중지는 서비스·wake lock을 해제하며 프로세스 재실행으로 예약을 복원하지 않습니다.
Android·데스크톱 재시도는 네트워크 오류에 최대 3회, 첫 시도 즉시·이후 각각 1초 간격입니다.
수동 재시도는 새 3회 주기를 즉시 시작합니다. Android는 프로세스 표시 상태 전환으로 복귀를 판정하고,
데스크톱은 3초 이상 비활성 상태에서 돌아오거나 UI tick 간격이 3초 이상 벌어졌을 때 SSH 응답을 확인합니다.
이때 펼쳐 둔 호스트의 목록 연결도 확인하며, 만료된 연결은 다시 열지 않고 마지막 사용 시각도 갱신하지 않습니다.
짧은 창 전환은 포커스와 창 크기만 갱신합니다. Local은 연결된 control client의 이벤트를 따르고 세션 선택 화면은 목록을 갱신합니다.
네트워크 재시도를 소진한 연결은 짧은 전환에서도 복귀 시 재시도하며 사용자 정지는 유지합니다.
데스크톱은 연결 중 재시도 버튼을 터미널 위에 표시합니다. 버튼이 사라질 때 화면 높이가 바뀌어 다시 캡처하는 일을 막습니다.
데스크톱 UI tick은 출력·상태 변화·크기 조정·드래그·시간 제한 스낵바가 있거나 그 뒤 1.5초 동안 16ms로 돌고,
한가하면 활성 창 100ms·비활성 250ms로 늘립니다. 키·마우스 누름과 원격 입력 전송은 다음 tick을 즉시 깨웁니다(`desktop/src/cadence.rs`).
기기 로컬 `desktopPowerSaving`(기본 `system`)이 macOS 저전력 모드·Windows 배터리 절약 모드·Linux ACPI `low-power` 프로필(30초마다 확인, `desktop/src/power.rs`)을 따르거나
`always`·`off`로 덮어씁니다. 절전 중에는 활동 중 16ms를 유지하고
활동 뒤 유지 시간을 0.75초, 한가할 때를 250ms·500ms로 바꿉니다. 전원 연결 여부만으로는 바꾸지 않습니다.
Android 연결 어댑터의 상태·출력 폴링은 출력·상태 변화·요청 완료·크기 조정·복구·표시 대기가 있거나 그 뒤 1.5초 동안 16ms·8ms로 돌고,
한가하면 둘 다 100ms로 늘립니다. 입력·조작 요청·화면 연결·전면 복귀는 두 루프를 즉시 깨웁니다(`core/PollCadence.kt`).
Android 복귀 시 네트워크 소진은 새 주기를 시작하지만 사용자 정지는 유지합니다.
루트 뒤로가기는 [Android 기본 백그라운드 전환](https://developer.android.com/guide/components/activities/tasks-and-back-stack#back-press-behavior)을 사용합니다.
최근 앱 제거는 앱 모델·연결·관측/동기화 작업을 닫으며 원격 tmux에는 종료 명령을 보내지 않습니다.
Android 서비스 등록 기준은 [specialUse 문서](https://developer.android.com/develop/background-work/services/fgs/service-types#special-use),
IME 콜백은 [키보드 동기화 문서](https://developer.android.com/develop/ui/views/layout/sw-keyboard)를 따릅니다.

## Android 작업 공간과 렌더러 소유권

`WorkspaceState`는 Kotlin의 순수 분할 트리·그룹별 탭·선택 모델이고 `AppModel`은 탭 ID와 Rust 연결 어댑터를 연결합니다.
호스트/세션 예약은 연결 시작 전에 이루어지며 알림·탐색기·모바일 시트가 같은 탭 경로를 사용합니다.
`ClientConnection.generation`은 지연된 대상 선택에 쓰는 읽기 전용 어댑터 세대입니다. Rust wire·UniFFI 형식은 유지합니다.

`App`은 창의 사용 가능한 너비 840dp를 기준으로 화면을 선택합니다. Android 입력 기능은
화면 배치와 별개이며 입력 도구·볼륨키는 활성 탭에만 등록합니다. 좁은 창의 하단 가로 탭은 전체 연결 목록을 사용하고 스크롤 상태는 선택 연결의 구성 수명 바깥에 둡니다. 알림은 버튼 기준 팝업이며 IME를 제외한 화면 공간으로 제한합니다. 여러 표면의 모달 입력 차단은 모델의 소유자 집합으로 공유합니다.
`AndroidTerminalResources`는 Activity 안에서 연결별 WebView를 보관합니다. 숨긴 표면은 unbind하고 입력·크기 요청을 막으며,
탭 닫기와 Activity 해제 때 WebView를 정리합니다. 프로세스 소유 Rust 엔진과 연결 수명은 그대로 유지합니다.
`WorkspaceRepository`는 별도 기기 로컬 `workspace-layout.json`에 그룹 구조·비율만 원자적으로 저장합니다.

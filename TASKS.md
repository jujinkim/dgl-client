# 남은 작업

기본 검사는 기능·유닛 테스트입니다. 아래에는 실제 환경에서 확인하거나 구현을 보완할 항목을 모았습니다. [검증 범위](docs/VALIDATION.md) · [이전 검증 기록](docs/HISTORY.md)

## 바이브 제품화

### 다음 작업 인계

**V06 · 대화 본문과 도구 출력** — V05와 같은 Codex 세션에서 이어가고 Ultra는 끈다. 대화와 작업 결과가 같은 본문 렌더러를 사용하므로 두 화면의 표시와 읽기 위치를 함께 검사할 수 있다.

시작할 때 `git status --short --branch`와 `git log -1 --oneline`으로 `main` 상태를 확인한다.
[사용 안내](docs/VIBE.md), [공통 계약](docs/CORE_API.md#바이브-채널), [검사 절차](docs/DEVELOPMENT.md#바이브-실행기와-클라이언트), [저장 범위](docs/SECURITY.md#바이브의-저장-범위와-권한)를 기준으로 아래 첫 미완료 작업을 진행한다.

1. [코어의 `build_messages`와 `links`](crates/dgl-core/src/vibe/model.rs)에서 본문·스트리밍 결과·링크 생성을 대조한다. 인라인 코드와 코드 블록 안의 링크는 열지 않고 프로젝트 상대 경로 검사를 유지한다.
2. [데스크톱 `markdown`·`chat_view`](desktop/src/vibe/activity.rs)와 [Android `Markdown`·`Conversation`](app/src/jvmSharedMain/kotlin/kim/jujin/dglc/ui/VibeActivity.kt)에서 표의 열 정렬·가로 스크롤, 목록, 강조, 코드 복사, 파일 링크와 도구 상세 펼침을 맞춘다. [데스크톱 작업 결과](desktop/src/vibe/tasks.rs)와 [Android 작업 결과](app/src/jvmSharedMain/kotlin/kim/jujin/dglc/ui/VibeTasks.kt)에서도 본문과 작업 선택을 확인한다.
3. [GPUI](desktop/src/vibe/tests.rs), [JVM](app/src/desktopTest/kotlin/kim/jujin/dglc/VibeWorkspaceTest.kt), [Android](androidApp/src/androidTest/kotlin/kim/jujin/dglc/AndroidVibeTest.kt)에서 미완성 문법, 긴 모델명·경로, 다국어와 대량 메시지를 모의한다. 과거 기록을 읽는 중 승인이나 새 출력이 도착해도 입력 포커스와 읽던 위치를 유지한다. 실제 CLI 호출은 제외한다.

### 작업을 마칠 때

1. 각 번호를 독립적으로 검증하고 커밋한다. 작업과 관련된 코드·테스트·번역·안내를 함께 반영한다. JVM·Android 검사 추가 시 결과 검증기의 명시적 목록도 맞춘다.
2. 변경한 계층부터 검사한다. Rust는 `cargo test --locked -p dgl-core vibe`, GPUI는 `cargo test --locked -p dgl-desktop vibe`, 실행기는 `python3 -m unittest scripts.tests.test_vibe`, JVM은 `:app:desktopTest`와 결과 검증기를 사용한다. UI 동작은 필요한 화면만 검사한다. Android 에뮬레이터는 전용 API 36을 사용하고 API 34는 제외한다.
3. 빌드할 때 버전과 대시보드 지침을 적용한다. 통과·실패·미실행을 구분하고 실기와 모의 검사를 구분한다. 미해결 조건은 재현 절차와 함께 남긴다. 유료 호출·실계정 설정 변경은 별도 요청 범위다.
4. 완료된 항목은 이 목록에서 제거하고 **다음 작업 인계**를 갱신한다. 다음 번호, 시작할 파일, 완료 기준, 남은 제약, 세션과 Ultra 권고 및 근거를 남긴다. 완료 내역은 커밋에서 확인한다.
5. 구현과 인계 문서를 같은 커밋에 포함하고 `git diff --cached --check`를 확인한다. `git push origin main` 후 로컬 HEAD와 원격 `refs/heads/main` 일치를 확인한다. 푸시 실패 시 미전송 커밋과 원인을 먼저 인계한다.

### 구현 순서와 완료 기준

세션 권고는 직전 작업과의 연관성을 기준으로 한다. 계약 변경과 동시성 위험이 커지면 인계 시 Ultra 사용 여부를 다시 판단한다.

- [ ] **V06 · 대화 본문과 도구 출력** (V05와 같은 세션, Ultra 끔)
  - 두 플랫폼에서 Markdown 표의 열 정렬·가로 스크롤, 목록, 강조, 코드 블록·복사와 파일 링크를 일치시킨다. 코드 안의 링크는 실행하지 않는다.
  - 스트리밍 중 미완성 문법, 긴 모델명·경로, 다국어, 대량 메시지, 도구 상세 펼침, 과거 읽기 중 승인 도착을 검사한다. 입력 포커스와 읽던 위치가 바뀌지 않아야 한다.
- [ ] **V07 · 연결 전환과 저장·승인 경합** (새 세션, Ultra 권장)
  - 호스트 자동 확인 연결에서 실제 탭으로 넘어갈 때와 수동 모드·백그라운드·재접속 경계에서 세대와 요청 ID를 추적한다. 유휴 60초 정리, 닫힌 탭 입력 차단과 불확실한 요청의 무재전송을 검사한다.
  - 두 클라이언트의 동시에 들어온 승인, AI 쓰기와 저장, 외부 파일 교체, worktree·서브모듈 변경, 응답 유실을 재현한다. 중복 적용이 없어야 하며 실패 시 원본·편집본·격리 작업을 보존해야 한다. 외부 프로그램의 마지막 검사 직후 쓰기 한계도 검토한다.
- [ ] **V08 · CLI 계약과 장애 복구** (새 세션, Ultra 권장)
  - `adapters.py`, `jobs.py`, `scripts/tests/vibe_cli_fixture.py`에서 Codex·Claude Code·AGY·Grok Build의 초기화·모델·훅·스트리밍·도구 권한·질문·중지·복원을 공급자별로 검사한다.
  - 인증 만료, 비활성 훅, 잘못된 메시지, 프로세스 종료, 중복 이벤트와 관리자 재시작을 모의한다. 불명확한 권한은 승인하지 않고 원인과 복구 동작을 표시한다. 실계정 검증은 V10에 남긴다.
- [ ] **V09 · 화면 및 조작 최종 인수** (새 세션, Ultra 끔)
  - [화면 검사 절차](docs/DEVELOPMENT.md#바이브-실행기와-클라이언트)의 크기별로 샘플과 격리 SSH 화면을 비교한다. 최초 등록·빈 상태·오프라인·복구·저장 충돌·승인·diff·터미널을 포함한다.
  - 한·영·일, 라이트·다크, 긴 이름, 작은 창, IME·회전·멀티윈도우, 키보드·스크린리더·터치 영역을 확인한다. 주요 동작 잘림과 포커스 이동을 수정하고 해당 화면만 재확인한다. 캡처는 `artifacts/vibe-ux/`에 둔다.
- [ ] **V10 · 실환경 인수와 출시 판단** (새 세션, Ultra 끔)
  - 별도 요청 범위에서 실제 CLI 버전별 로그인·훅 신뢰·모델·유료 응답·권한 카드·승인 후 업데이트를 확인한다. 데스크톱 종료 후 Android 실기에서 같은 계정의 작업·질문을 이어받고 결과가 한 번만 반영되는지 확인한다.
  - Windows Local·OpenSSH의 psmux 관리 세션 생성과 15분 유휴 정리는 사용자 실기 결과로 확인한다. 아래 OS별 인수와 배포 전 목록을 대조한다. 버전별 실측 결과, 미검증 범위와 출시를 막는 결함을 구분한다.

## 기능 인수

- [ ] SFTP 탐색기와 Finder·Windows 탐색기·Linux 파일 관리자(X11·Wayland) 사이에서 일반 파일을 양방향으로 끌어 놓고, 폴더나 심볼릭 링크가 섞인 업로드의 전체 거절과 기존 파일 보존을 확인. 전송 중 같은 탭을 터미널로 전환해 전송 지속·초점·키 입력을 확인하고, 다른 분할 그룹에 보이는 터미널도 조작한다. Windows 실기 확인은 사용자 담당.
- [ ] 데스크톱과 Android 실기에서 SFTP 내장 편집기의 한글 조합 입력, 찾기·바꾸기, 연결 복구 후 저장과 변경 사항 버리기를 확인한다. Android에서는 키보드를 연 상태로 화면을 회전해 편집본과 선택 범위를 확인한다.
- [ ] 데스크톱 실기에서 SFTP 파일을 더블 클릭해 **외부 앱으로 열기**를 선택하고 저장 시 자동 업로드와 연결 종료 시 임시 사본 정리를 확인한다. 전송 목록의 **바로 열기**와 **폴더 열기**도 확인한다. Windows에서는 파일 하나를 끌어 탐색기로 내보내거나 앱 안에 다시 놓을 때 종료나 재업로드가 없는지 확인한다.
- [ ] Android 시스템 선택기가 업로드에서 일반 파일 여러 개를 선택하도록 표시하는지 확인하고, 다운로드 저장 폴더의 기존 파일에 대한 덮어쓰기·취소를 실기에서 확인.
- [ ] Ubuntu 24.04·26.04 x86_64 DEB·AppImage GUI 실행, Secret Service 실제 저장 및 X11·Wayland 각각의
  시작→Local 연결→입력→종료 인수. [Linux 절차](docs/LINUX.md)
- [ ] Windows psmux 3.4 이상 실제 여러 세션 조회·전환·이름 변경·화면 복원·출력 흐름·작업 유지 인수.

- [ ] macOS 제목 표시줄 배경·기본 제목/신호등 버튼·드래그·resize·전체 화면 전환과 시스템 강조색 변경을 실제 창에서 확인.
- [ ] Windows 10/11 시스템 강조색 갱신·고대비 전환·기본 창 버튼/Snap과 Android 동적 강조색·API 35 이상 창 모드 제목 표시줄을 실제 환경에서 확인.
- [ ] 개편한 설정 화면을 실제 창·기기에서 확인. 데스크톱은 라이트/다크, ko/en/ja 카테고리 이름 길이, 400×300·640×480·1400×900 창,
  Tab/Enter/Esc, 강조·위험 버튼의 hover/focus, 단축키 드래그, 글꼴·바로 실행 편집기에서 돌아올 때 위치를 본다.
  Android는 폰의 목록→상세→뒤로(하드웨어·`뒤로` 버튼)와 포커스 복원, 태블릿 두 칸 화면, 단축키 드래그 위치를 보고
  설정 관련 계측 검사(`AndroidMobileInputTest`·`AndroidAppFlowTest`·`AndroidVolumeKeyTest`)를 실행한다.

- [ ] macOS 실제 GUI에서 호스트 등록→지문 확인→인증→tmux 선택→단절/재접속→종료 확인.
  실제 키보드·IME·clipboard·TUI·탭/resize와 Keychain 저장 후 재실행 포함.
- [ ] (우선) Windows MSVC x64 네이티브 빌드·포터블 ZIP 실행·개인키 선택·DPAPI·알림·GUI 확인.
  Windows 실기 검증은 사용자가 진행한다. [Windows 체크리스트](docs/WINDOWS.md)
- [ ] Windows에서 X·Alt+F4·Ctrl+Shift+Q로 종료한 뒤 기존 PID가 5초 이내에 사라지고 tmux·psmux 작업이 유지되는지 확인. [종료와 진단](docs/WINDOWS.md#종료와-진단)
- [ ] Android 물리 기기에서 실제 한국어/일본어 키보드, 선택·스크롤, Wi-Fi↔셀룰러 전환과 태블릿·폴더블 창 크기/마우스 조작 확인.
  삼성 키보드를 열자마자 한글을 입력할 때 조합 글자의 커서 부착·최종 문자열을 영문/숫자와 비교하고, 폰트 초기화 FAB가 키보드·포커스를 유지하는지 확인.
  길게 눌러 선택·끌어서 확장·복사·붙여넣기·링크 열기를 일반 셸·마우스 모드 TUI·비활성 pane·키보드 표시 상태에서 확인하고,
  haptic, IME가 뜨지 않는지, 마우스 모드에서 선택이 화면에 그려지는지 확인.
  키보드가 떠 있을 때 길게 눌러도 IME·선택이 유지되는지, 시스템 길게 누르기 지연 시간(짧게·길게)별로 손을 떼도 선택이 남는지,
  화면 폭으로 나뉜 긴 URL의 링크 인식과 `줄바꿈 없이` 복사를 확인.
  OSC 8 한글 문구나 웹 주소를 탭하거나 Ctrl+클릭하면 실제 목적지를 확인할 수 있고 원격 클릭·키보드 표시가 없는지 확인.
  키보드가 닫힌 상태에서 길게 눌러도 키보드가 뜨지 않고 선택이 유지되는지, 일반 텍스트 탭은 손을 뗄 때 키보드를 여는지,
  선택 시작·끝 핸들을 끌어 범위를 고칠 때 핸들 위치·손가락 오프셋·haptic·메뉴 재표시가 자연스러운지, 출력이 흐를 때 핸들이 따라가는지,
  `화면 터치 시 키보드 열기`를 끄면 탭이 키보드를 열지 않고 하단 키보드 버튼으로만 열리는지(실제 Chromium `inputmode=none` 동작) 확인.
  홈 이동·화면 잠금·기기별 절전 정책과 최근 앱 카드 swipe 후 연결/서비스 종료도 실기에서 확인.
- [ ] Android 가로 화면에서 IME가 남긴 높이가 고정 헤더·탭·입력 도구의 합보다 작아도 하단 입력 도구에 접근하도록 배치 보완.
  키보드가 닫힌 760×320dp에서 패널 도구를 펼칠 때도 발생한다. 패널 도구를 접으면 공간을 확보할 수 있다.
  API36/Gboard의 800×411dp 가로 화면에서 하단 도구가 키보드에 가려진다.
- [ ] 같은 tmux 창을 데스크톱과 Android 실기에서 함께 열고 창 크기가 마지막 포커스·입력 기기를 따르는지 확인.
  데스크톱 창 활성화·탭 전환·절전 복귀, Android 앱 복귀·IME 입력·마우스 모드 탭, 한쪽 Wi-Fi 단절 후 자동 재접속이 크기를 빼앗지 않는지 포함.
- [ ] 각 플랫폼의 생성·이름 변경·삭제 취소, 빈 목록·오류·복구 화면과 보호 저장 실패 상태를 실제 화면에서 인수.
- [ ] 데스크톱 OS 접근성 브리지·스크린리더 지원 검토.

## 에이전트 상태 HUD

- [ ] 호스트의 훅 설정에서 동의한 CLI만 설치·해제되는지 실제 환경에서 확인. [에이전트 상태](docs/AGENT_STATUS.md#에이전트-상태-hud)
- [ ] Claude 남은 실기: 원격 SSH 호스트, npm 런처 설치, API 키·Bedrock 계정, project·local·managed 설정의 `env`가 같은 키를 덮는 경우, 해제 후 원래 값 복원.
- [ ] Codex 남은 실기·개선: 원격 Linux 호스트(`/proc` 작업 디렉터리, `ss -xp` 소켓 대응은 합성 출력 검사만), 같은 디렉터리 여러 TUI 중 한 곳의 `/new`·`/resume`(현재 버림),
  `codex --cd`의 이후 `/new`, IDE·데스크톱 앱이 같은 데몬을 쓰는 경우, 추론 수준을 직접 고른 스레드의 state DB 값.
- [ ] AGY 남은 실기: 사용자 statusline이 있을 때 출력 유지, 해제 후 복원, quota 버킷 ID의 사람이 읽을 이름 표시.
- [ ] 실제 Grok Build 세션 폴더의 `signals.json`·`usage.json` 구조와 `StopFailure`의 `errorType`/`error` 키 확인.
- [ ] 상태바·좌우 사이드바·설정과 Android 바텀시트를 macOS·Windows·Android에서 확인. 탭·pane 전환에 따른 포그라운드 CLI 표시, 왼쪽 패널 높이 복원, 우측 사이드바 접기·좁은 창 전환, 좁은 폭에서의 항목 생략 순서를 포함한다.
- [ ] 상세 상태 수집을 켠 실제 구독 계정에서 Codex app-server 한도와 Grok ACP 크레딧의 잔여량·초기화 시각을 확인.
- [ ] 추가 선택 소스 검토. AGY `agy -p /usage` 수동 조회, Grok statusline, Codex MCP statusline 공급자가 대상이다. 대화 파일 접근을 도입할 때는 별도 동의와 문서 공개가 필요하다.

## 배포 전

- [ ] 현재 Rust/Gradle/npm 의존성의 라이선스 검토 및 실제 전달물 고지 확인.
- [ ] 의존성 예외를 2026-12-15까지 재검토(만료 2027-01-27). GPUI의 유지보수 중단 간접 의존성(pin-utils 포함)·
  호환 수정판 제약, uniffi 코드 생성의 basic-toml, AGP의 guava 선택을 추적하고 상위 갱신 시 예외를 제거한다.
- [ ] RSA 수정판 `>=0.10.0`을 허용하는 russh 릴리스로 갱신. 현재 `russh 0.65.0`은 `rsa =0.10.0-rc.18`을
  고정하므로 기존 RSA 키 지원을 유지하며 임의 교체하지 않는다.
- [ ] Android 정식 서명, macOS Developer ID·공증 방식 결정과 산출물 검사.
- [ ] Windows Store 제출(포터블 ZIP 이후 후속): Partner Center 앱 이름 예약 후 `AppxManifest.xml` Identity 교체,
  개인정보처리방침 URL 준비, `-Msix` 빌드와 개발자 모드 등록으로 실행·DPAPI·알림 확인 후 제출.
  ZIP은 미서명으로 유지한다([Windows 안내](docs/WINDOWS.md#4-microsoft-store-msix)).
  **Identity 교체 상태: 미완료.** 사용자가 완료했다고 명시적으로 알리기 전까지 완료로 바꾸지 않는다.
- [ ] GitHub Secret scanning·Push protection 상태 확인. 미확인 상태를 활성으로 기재하지 않는다.

## 별도 요청 시 진행

- 정확한 첫 표시 프레임 계측·성능 인수·장시간 자원 검사: [성능 계약](docs/PERFORMANCE.md).
  현재 Android 계측은 SSHJ 참조 엔진으로 WebView를 구동하므로 Rust 엔진 수치가 필요하면 하네스를 Rust 연결로 옮긴다.
- 실제 CLI 전체 로그인·승인 흐름, 장시간 재접속, macOS/Windows OS 알림 실기.
  AGY·Grok Build의 실제 로그인·유료 호출 전체 흐름을 포함한다.
- WSL 연동·사용자 데이터 이전. 현재 실행·자동 이전 기능으로 안내하지 않는다.

## 검사 보완

- [ ] `security/lint-reviews.json`의 2026-11-22 재검토 기한이 지난 진단을 현재 Android lint 보고서와 대조하고 `verify_lint.py`를 다시 실행한다.
- [ ] `AgentNotificationTest#channelPermissionAndClickIntentRetainOnlyEventId`는 시작 시 알림 권한이 허용돼 있으면
  권한 회수로 앱 프로세스가 종료되어 실패한다. 시작 상태와 무관하게 회수 경로를 검사하도록 고친다.

Android 선택 검사는 API 35·36을 사용합니다. API 34는 앱의 최소 지원 버전으로 유지합니다.

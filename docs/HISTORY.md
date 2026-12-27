# 과거 결정·검증 요약

현재 사용·개발 절차는 [문서 목록](README.md), 미완료 작업은 [작업 목록](../TASKS.md)에 있습니다. 아래 결과는 각 시점의 코드와 실행 환경에 해당합니다.

## 2026년 10월 · JVM에서 Rust로 전환

- 10월 23일 JVM MVP는 KMP/Compose·SSHJ·JediTerm·xterm.js로 호스트키 확인, Control Mode 세션 관리, 화면 복원과 재접속을 구현했습니다. tmux 3.3a·3.7c와 Android 에뮬레이터를 검증한 당시 실행 기록이 남아 있습니다. JVM용 Windows MSI/EXE와 두 사용자 DPAPI 검사는 Windows에서 실행하지 않았습니다. [JVM 시점 CI](https://github.com/jujinkim/dgl-client/actions/runs/39898373064)
- 같은 날 JVM 장시간 자원 검사에서 데스크톱 tmux 3.3a는 통과했고 3.7c는 출력 중 RSS 증가량이 47.8125 MiB로 32 MiB 상한을 넘었습니다. Android는 API 34만 완료했고 사용자 요청으로 API 35 실행 중에 중단했습니다. API 36은 시작하지 않았습니다. 당시 로컬 측정 원본은 `artifacts/resources-soak-20261023T*/`에 있습니다.
- 10월 24일 제품 엔진을 Rust/russh로 통일하고 Android에 UniFFI, 데스크톱에 GPUI/alacritty_terminal을 연결했습니다. 기존 JVM 엔진·렌더러는 회귀 검사용으로 분리했습니다. 이후 JVM 설치 패키저와 Temurin 소스 수집 도구는 제거했고 제3자 라이선스 원문·해시는 보존했습니다.
- 앱 식별자를 `kim.jujin.dglc`로 통일하고, tmux가 선택한 창의 보이는 pane 전체를 서버 좌표에 맞춰 표시했습니다. 렌더링 세대와 입력 포커스를 분리해 다른 pane으로 이동해도 기존 화면과 로컬 기록을 유지하도록 했습니다. 격리 tmux 3.3a의 공유 fixture에서 간헐적인 세션 생성 오류가 있어 각 검사에 새 fixture를 사용하는 방식으로 확인했습니다.
- 성능 인수와 기본 기능 검사를 분리했습니다. API36/WebView 133의 첫 표시 프레임 진단에서 정상·지연·무변화 입력 17건 모두 화면의 최초 표시를 입증하지 못했습니다(`proven=0`, `unresolved=17`, `invalid_trace`). GPU·컴포지터와 Android surface 사이의 연결이 없었습니다. 이전 Android 앱의 비교 기준선은 재생성할 수 없어 상대 성능 판정을 보류했습니다. [성능 계약](PERFORMANCE.md)

## 2026년 10~11월 · 작업 공간·복구·입력

- 호스트·세션별 탭 재사용, 데스크톱과 Android 대화면의 분할 작업 공간, 호스트 트리와 기기별 배치를 도입했습니다. 공통 버전은 Cargo workspace에서 관리하고, 앱·UI 아이콘과 한국어·영어·일본어 문구는 공유 원본에서 생성하도록 했습니다.
- Android는 연결 수명을 프로세스에 두고 Activity·WebView 재생성과 분리했습니다. 포그라운드 서비스, 백그라운드 자동 중지 후 복귀, 신선한 렌더 ACK 뒤 입력 허용, 같은 창으로 돌아올 때 이전 화면을 유지하는 동작을 추가했습니다. API36 선택 계측에서 복귀·탭·IME 경로 일부를 확인했고 물리 기기·삼성 키보드 인수는 별도로 남겼습니다. 800×411dp 가로 모드의 하단 도구 가림과 API36 첫 표시 프레임은 각각 별개 문제로 기록했습니다.
- 공통 키 인코더, 모바일 입력 도구·초안, 길게 눌러 선택·복사, 사용자 단축키, 데스크톱 OSC 52·tmux 버퍼 복사와 대체 화면 스크롤 보정을 추가했습니다. 데스크톱은 활동 여부와 절전 설정에 따라 대기 중 UI 갱신 빈도를 낮췄습니다.
- tmux 3.7 미만에서 세션을 잃은 control client의 format 구독이 서버를 종료시키는 문제를 찾아 주기 조회로 바꿨습니다. tmux 3.3a·3.7c 격리 검사로 확인했습니다. 연결을 다시 열 때는 서버의 활성 창·pane을 다시 읽고 실패한 입력을 재전송하지 않습니다.

## 2026년 11월 · 보안·플랫폼·배포

- SSH 엔진을 `russh 0.65.0`으로 갱신하고 채널 요청·쓰기에 제한 시간을 적용했습니다. 로컬 fixture로 키 검증, 채널 정지, 부분 입력 미재전송과 오래된 대상 거부를 검사했습니다. 의존성·고지 검사에 Rust를 포함하고 보안 workflow는 수동 실행으로 운영했습니다. 당시 JVM MVP의 371개 버전 감사 결과나 11월 11일의 OSV 예외 20건은 해당 시점의 기록입니다. [현재 보안 모델](SECURITY.md)
- 데스크톱 Local, Windows psmux, Linux Secret Service·AppImage와 파일 기반 설정 내보내기·가져오기·동기화를 도입했습니다. 격리 tmux·psmux fixture와 플랫폼별 어댑터 검사를 사용했습니다. Windows 실기와 실제 클라우드 전송은 별도 인수로 남겼습니다.
- Android Release R8 난독화와 리소스 축소를 켜고, API36에서 난독화 전후 Release 덮어 설치 후 저장 데이터·지문과 SSH/tmux 재연결을 확인했습니다. 신규 설정 화면은 데스크톱 GPUI 자동 검사 및 Android 빌드·lint로 확인했습니다.

## 에이전트 훅과 상태 관측

초기 훅 검증에서 Codex 0.163.0의 세션 시작·프롬프트 제출·도구 전후·Stop·하위 에이전트 시작/종료 이벤트를 받았습니다. Claude Code 2.1.310에서는 이들 이벤트와 AskUserQuestion·PermissionRequest·PostToolUseFailure·SessionEnd를 확인했습니다. Codex PermissionRequest·Interrupt·SessionEnd와 Claude StopFailure는 실제 수신을 확인하지 못했습니다.

11월 22일에는 임시 HOME·독립 tmux를 사용한 로컬 macOS 환경에서 다음을 확인했습니다.

| CLI | 확인한 상태 |
|---|---|
| Claude Code 2.1.330 | 구독 계정에서 상세 수집 mod가 PID 파일을 쓰고, 모델·컨텍스트 구성·캐시·비용·5시간/7일 한도와 구독 추정값이 해당 pane에 연결됐습니다. |
| Codex 0.171.0 | app-server 데몬과 TUI를 구분한 뒤 여러 pane과 같은 작업 디렉터리의 TUI 세 개에 스레드·모델·컨텍스트·캐시가 각각 연결됐습니다. 어느 TUI에서 생겼는지 확정할 수 없는 `/new` 스레드는 버렸습니다. |
| AGY 1.5.14 | Google AI Pro 계정의 statusline 래퍼가 pane을 식별했고 모델·effort·컨텍스트·캐시·플랜·quota 버킷과 훅 이벤트를 받았습니다. |

Grok Build 실계정·원격 SSH·다른 계정 유형과 OS 알림 클릭은 이 확인 범위 밖입니다. Linux 소켓 매핑은 합성 출력으로 검사했습니다. 상세 변경은 `063c78a`, `902a9f8`, `97c9b8d`에 있습니다. [현재 수집 계약](AGENT_STATUS.md) · [남은 실기 항목](../TASKS.md#에이전트-상태-hud)

## 2026년 11월 말~12월 · SFTP와 데스크톱 배포

- SFTP 탐색·전송은 일반 파일과 폴더·링크가 섞인 업로드를 쓰기 전에 구분하고, 덮어쓰기·취소·재시도를 지원하도록 했습니다. 격리 OpenSSH/tmux 3.7c에서 작업 폴더 조회와 파일 왕복을 확인했습니다. 12월 1일 별도 패널을 연결 탭 안의 터미널/SFTP 전환으로 교체했습니다(`92d7d5c`). [사용 안내](USAGE.md#sftp-파일-전송-experiment)
- 12월 3일 Ubuntu 24.04에서 네이티브 빌드·단위·격리 Local 검사와 AppImage 생성·추출을 확인했습니다(`1d16639`). X11·Wayland GUI와 Secret Service 실기는 남겼습니다. v0.2.12 데스크톱 사전 릴리스에 macOS ARM64 ZIP·Windows x64 ZIP·Linux x86_64 AppImage를 첨부했습니다. [Linux CI](https://github.com/jujinkim/dgl-client/actions/runs/47042580278) · [v0.2.12 배포본](https://github.com/jujinkim/dgl-client/releases/tag/v0.2.12)
- Android는 최소 지원 버전 34를 유지하고 선택 계측 매트릭스를 API 35·36으로 조정했습니다(`86b0b31`). 12월 6일 0.2.15까지 CLI별 훅 변경 동의, 전면 pane의 상태 표시와 선택형 worktree 실행을 반영했습니다.

## 바이브 출시 판단

2026년 12월 27일 DGL 0.4.5.432 기준 **출시 보류**입니다. macOS 26.6.2 ARM64에서 실제 CLI를 시작할 때 임시 HOME과 빈 작업 폴더를 사용하고 외부 네트워크와 기존 계정 접근을 차단했습니다. 초기화 응답과 미로그인 상태까지만 확인했습니다.

| 실제 CLI | 확인한 범위 | 결과 |
|---|---|---|
| Codex 0.180.0 | App Server 초기화·`account/read` | 초기화 성공, 계정 없음. CLI가 생성한 스키마에 맞는 두 가지 파일 권한 요청을 모의해 선택 필드가 `null`일 때 카드가 누락되는 문제를 수정했습니다. |
| Claude Code 2.1.358 | 수동 권한·호스트 응답 옵션을 지정한 스트림 초기화, 별도 인증 상태 조회 | 초기화 성공, 모델 목록 반환, 미로그인 확인. 버전 링크가 macOS 앱 번들을 가리키면 네이티브 설치를 찾지 못하던 문제를 수정하고 설치 경로를 다시 확인했습니다. |
| AGY 1.6.0 | ACP 초기화·`session/new` | 프로토콜 1과 세션 불러오기 지원 응답. 로컬 통신을 허용하자 새 세션은 인증 필요(`-32000`)로 거절됐습니다. |
| Grok Build | Homebrew 설치 목록에 2.0.25 표시 | 격리 환경에서 `grok --version`이 8초와 25초 검사 모두 응답하지 않았습니다. 재검사 때 Gatekeeper 심사와 해당 실행 파일의 AppleSystemPolicy 차단 로그를 확인했습니다. 격리 속성과 보안 정책은 유지했습니다. 실행 버전과 ACP 초기화는 미확인입니다. |

0.4.5.442에서는 Codex 0.180.0이 첫 턴에 실행하는 시작 훅을 CLI 검사 중에 기다리던 문제를 수정했습니다. macOS의 기존 로그인 계정으로 DGL 훅 11개의 활성화·신뢰 상태, 모델 목록과 임시 스레드 생성을 확인했습니다. 새 대화와 복원 후 첫 턴의 실제 훅 수신은 임시 HOME에서 같은 CLI와 로컬 모의 모델 서버로 확인했습니다. 실계정 모델 호출·유료 응답·업데이트는 미실행입니다. 업데이트 승인·사용 중 차단·재검사는 명령을 모의했습니다.

0.4.5.443에서는 AGY 1.6.0이 세션을 열 때 시작 훅을 보내지 않아 설치 후에도 연결에 실패하던 문제를 수정했습니다. 외부 통신을 차단한 임시 HOME에서 실제 AGY가 새 대화의 첫 요청에 `SessionStart`, 복원한 대화에 `PreInvocation`을 보낸 것을 확인했습니다. Claude Code 2.1.358은 사용자 요청 전에 시작 훅이 실행됐습니다. Grok Build는 버전 확인 중 응답이 없어 실제 훅 실행은 확인하지 못했습니다.

[격리 인계](DEVELOPMENT.md#데스크톱에서-android로-질문-인계)에는 실제 OpenSSH·tmux 3.7c와 모의 Codex를 사용했습니다. GPUI 검사 프로세스가 종료된 뒤 API 36 에뮬레이터에서 원래 질문에 답하고 한 번 승인했습니다. 호스트의 작업 ID와 기록, 모의 CLI의 쓰기 횟수로 중복이 없음을 확인했습니다. 답변이 CLI 발화로 표시되고 승인 기록이 비어 보이던 문제를 두 클라이언트에서 수정했습니다.

Android 물리 기기, VoiceOver·TalkBack 낭독과 Windows Local·OpenSSH의 psmux 15분 유휴 종료는 미검증입니다. macOS·Windows·Ubuntu의 [기능 인수](../TASKS.md#기능-인수)도 남아 있습니다.

0.4.5.432의 Android lint 보고서에 경고 12건이 있었고 기존 검토와 일치한 항목은 6건입니다. `verify_lint.py`는 만료된 검토, `audit_dependencies.py`는 재검토일을 넘긴 예외에서 실패했습니다. Gradle·npm 런타임 라이선스 자료 122건과 네이티브 고지는 검사했으나 Rust 및 최종 전달물 고지, 플랫폼별 서명과 실기 인수는 [배포 전 목록](../TASKS.md#배포-전)에 남아 있습니다.

### 배포 검사 재검토

2026년 12월 27일 AndroidX Activity와 계측 러너, SSHJ·Bouncy Castle·SLF4J 참조 테스트 의존성을 갱신해 lint 경고를 12건에서 4건으로 줄였습니다. targetSdk와 Kotlin 라이브러리 3건은 [개별 검토 조건](../security/lint-reviews.json)을 확인했습니다. 격리 OpenSSH·tmux 3.7c에서 JVM 참조 검사 178개가 통과했습니다.

0.4.5.433에서 russh·RSA와 관련 의존성을 갱신하고 데스크톱 시간 처리를 Jiff로 통일했습니다. Android 계측 호스트의 13개 구성도 감사에 포함했습니다. OSV 대조 결과 1,348개 버전 중 차단 0건, 한시 예외 19건(데스크톱 실행 11건·빌드 8건)이었습니다. Linux 실행 경로 5건의 분류를 수정하고 각 타깃을 명시했습니다. 데스크톱은 Metal 컴파일러가 없어 런타임 셰이더로 242개를 통과했고 4개는 미실행입니다. 실기·실계정과 최종 배포물 인수는 남아 있어 **출시 보류**를 유지했습니다.

0.4.5.434에서 SSH 일반 셸의 PATH가 비어 있을 때도 기본 관측기가 시스템 `ps`를 찾도록 수정했습니다. 격리 검사에서는 SSH와 tmux가 같은 임시 HOME을 사용하는지 모의 훅 실행 전에 확인합니다. 일반 경로와 로그인 셸 전용 경로에서 각각 OpenSSH 검사 11개가 통과했습니다. API 36 에뮬레이터의 320dp 한국어 화면에서 승인·편집·SSH·회전 검사 1개가 통과했습니다.

### Android 가로 화면 입력

0.4.5.435에서 API 36 에뮬레이터와 Gboard로 패널 도구를 펼친 채 760×320dp의 하단 입력 도구와 800×411dp의 키보드 위 버튼 위치를 확인했습니다. 화면 이동 모드에서 키보드를 열고 닫아도 같은 WebView와 원격 격자 크기를 유지했습니다. 연결은 모의 객체를 사용했습니다.

### Android 알림 권한

API 36 전용 에뮬레이터에서 알림 권한을 허용한 경우와 거부한 경우 모두 계측 전에 권한을 회수했습니다. 앱 내 거부 처리, 권한 재허용 후 실제 알림 발송과 클릭, 검사 후 원래 권한 복원을 확인했습니다.

## 과거 파일 찾기

초기 JVM 자료는 10월 정리 전 커밋 `5fa6b99`에서, 12월 문서 통합 전 기록은 `c24b2c9`에서 확인할 수 있습니다.

```sh
git show 5fa6b99:NEXT_WORK.md
git show 5fa6b99:docs/VALIDATION.md
git show 5fa6b99:docs/ARCHITECTURE_MIGRATION.md
git show 5fa6b99:docs/migration/R1_BASELINE.md
git show 5fa6b99:scripts/verify_windows_installers.py
git show c24b2c9:docs/HISTORY.md
git log --all --oneline -- docs scripts
```

원문 요구사항과 SHA-256은 [KICKOFF_PROMPT.md](../KICKOFF_PROMPT.md)에 그대로 보존합니다.

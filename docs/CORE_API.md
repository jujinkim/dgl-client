# 공통 코어 계약

현재 Rust 코어와 Android·데스크톱 어댑터의 계약입니다. 이름은 언어 중립 명세이며 실제 구현 매핑을 아래에 기록합니다.
`fixtures/migration/contract-v1.json`은 Kotlin/Rust가 함께 읽는 저장·프로토콜 호환 fixture입니다.

## 모듈과 공개 값

| 모듈 | 소유권 |
|---|---|
| `crates/dgl-core` | 순수 모델/설정/입력, SSH·Local, tmux/psmux 파싱·명령·레이아웃, 연결·복구·출력 제어 |
| `crates/dgl-uniffi` | Android용 외부 객체(`NativeConnection`·`NativeAgentInbox`·`NativeFiles`·`NativeFileTransfer`)·JSON/바이트 변환·`CoreError` 변환, async `shutdown`. 함수는 `configure_language`, `session_list_revision`, `generate_key`·`public_key`, `encode_terminal_input`, `new_sync_document`·`exchange_sync`·`acknowledge_sync`, `export_settings`·`import_settings`다. Kotlin은 연결 상태·출력·전송 경과를 polling한다. SFTP의 `Documents` 콜백은 Android 문서 제공자의 파일 접근을 담당한다 |
| `desktop` | GPUI 후보(macOS·Windows·Linux), 터미널 엔진/그리기/IME/포커스, OS 보안 저장 |
| `:coreBindings` | 빌드 산출물만 보유: `scripts/build_rust_android.py`가 만드는 생성 Kotlin 바인딩(`src/main/kotlin/uniffi`, JNA 로딩 포함)·`jniLibs`, `scripts/collect_rust_notices.py`가 만드는 Rust 고지 assets |
| `:mobileUi` | Rust 연결 어댑터(`RustClientConnection`·`RustAgentInbox`·`RustKeyTools`·`RustFileSync`·`RustFileTabs`·`RustLocalization`). Compose·ViewModel은 없다 |
| `:app` | 공통 모델·Compose 화면, Android WebView/xterm.js 렌더러(`androidMain`), Keystore 자격 증명 저장(`AndroidCredentialStore`)·설정 저장소; 이전 연결 엔진은 referenceTest 전용 |
| `:androidApp` | Activity·Application·연결 서비스·알림, 엔진 조립(`EngineFactory.kt`) |

`dgl-core` 모듈: `model`(호스트·설정·자격 증명), `connection`(actor·상태·Action), `command`(형식화된 tmux 조작), `protocol`(Control Mode 파서),
`flow`(세대·출력 큐), 내부 `transport`(SSH 채널·Local 자식 프로세스 공통 전송), `ssh`(russh 연결·키·tmux 탐지), `local`(Local tmux·psmux 탐지·실행),
내부 `title`(OSC 제목 조회 예약), `input`(키 인코더), `scroll`(`ScrollAssist`·`PageScroll`: 마우스 추적 없는 대체 화면의 휠·드래그를 PageUp/PageDown으로),
`agent`(관측·Inbox), `launcher`(CLI 실행 옵션·명령 조합), `sftp`(원격 폴더 탐색·파일 전송), `sync`(내보내기·파일 동기화 허용 목록), `accent`(강조 선택), `i18n`(`locales/*.json`에서 생성한 카탈로그).

코어에 Compose/GPUI/JNI 객체, OS 창을 넣지 않는다. 코어가 만드는 UI 문구(재시도 안내 등)는 `i18n` 카탈로그만 사용한다. 모듈 경로가 없는 이름은
언어 중립 API 명세이고 실제 후보는 아래 매핑을 사용한다. 모듈 경로·`State` 필드로 적은 이름은 실제 Rust 타입이다.

- `ConnectionHandle`: 생성 후 재사용하지 않는 opaque ID. `close` 이후 모든 일반 호출은 `Closed`.
- `State.session_list_revision`은 현재 연결에서 마지막으로 반영한 tmux 전체 목록의 조회 시작 번호다. 현재 세대에서 목록을 받기 전에는 0이다. UI는 탭 대상을 정할 때 `session_list_revision()`을 읽고 그보다 나중에 시작한 같은 호스트의 조회 결과로 탭을 정리한다.
- `flow::Generation { connection, pane, size }`: 연결(`State.generation`)마다 하나인 u64 카운터 묶음이며 패널별 세대는 없다.
  시작값은 `{1, 0, 0}`이다.
  - `connection`: SSH 연결 시도·세션 하나가 끝날 때(재접속 전)와 종료 시 증가하며 이때 `pane`/`window`/`render_targets`를 비운다.
  - `pane`: 입력 포커스 세대다. 목록 갱신으로 활성 pane(`State.pane`)이 바뀔 때, 일반 shell 진입, control client를 닫고 MissingSession으로 전환할 때 증가한다.
  - `size`: 연결 전체 공용 카운터다. pane 화면을 캡처할 때마다(크기·모드 변경, 강제·일시정지 복원) 1 증가하고, 일반 shell resize도 증가시킨다.
- `flow::PaneTarget { connection, pane_id, generation }`: `connection`은 연결 핸들이다. 입력을 만들 때 `Connection::target()`
  (`State::input_target()`, 현재 포커스 pane + 현재 `State.generation`)을 캡처하며 송신 시 UI의 현재 포커스를 다시 조회하지 않는다.
- 렌더 target: `State.render_targets`(pane ID → PaneTarget)는 캡처 시점의 연결 세대, `pane: 0`, 증가한 `size`로 만든다.
  `pane` 필드를 항상 0으로 두므로 포커스 변경은 렌더 target을 무효화하지 않는다. 보이지 않게 된 pane의 항목은 제거한다.
  일반 shell은 `pane_id: "shell"` 하나이며 입력 target과 같다.
- `State::accepts_output(target)`: shell은 입력 target과 완전히 같을 때, 그 외는 `render_targets[pane_id]`와 같고
  단계가 Ready/Restoring일 때만 true다. UniFFI `NativeConnection.accepts_output(target_json)`이 같은 판정을 노출한다.
- `Command { requestId, operation }`: 세션/창/패널 생성·선택·이름 변경·분할·resize·삭제,
  창 크기 되찾기(`claimSize`), 새로고침, snapshot, `checkConnection`. raw shell/control 문자열을 일반 UI에 노출하지 않는다.
- `Action::AgentSetup`의 `inspect`는 설정 경로와 변경 내용을 조회한다. `install`·`remove`는 검사 결과의 `token`과 사용자가 해당 작업에 동의한 CLI 목록 `changeAgents`를 요구한다. 설치할 때 `statusAgents`는 그중 상세 수집을 선택한 CLI만 담는다.
- `dgl_core::Error`: 필드 없는 enum이다. Authentication, HostKeyUnknown, HostKeyChanged, Network, Protocol,
  MissingSession, Storage, StorageUnavailable, StorageLocked, LocalToolMissing, LocalToolUnsupported, LocalToolPermission,
  InvalidArgument, QueueFull, NotReady, StaleGeneration, Cancelled, Closed.
  JSON(`State.error`, 완료 결과 `error`)과 `Display`는 변형 이름 문자열이다. UniFFI는 이를 `CoreError::Failure { code }`
  (Kotlin `CoreException.Failure.code`)로 전달하며 `code`가 같은 변형 이름이다. 작업·재시도 여부·진단 필드는 없다.
  Linux Secret Service의 `StorageUnavailable`·`StorageLocked` 안내 문구는 데스크톱 `storage::hint`가 UI 문구 카탈로그에서 고른다.
- 진단은 오류와 별개인 `State.diagnostics`(`ssh::Probe { stage, exit_status, outcome, path, version }`)다.
  tmux 탐지 단계·종료 코드·결과·찾은 경로와 미지원 시 `tmux -V` 결과(최대 128자)만 담으며 비밀번호/키/터미널 출력/사용자 입력을 포함하지 않는다.
- `StateEvent { sequence, connectionGeneration, state }`: 연결 단계, 신뢰 요청,
  기본값 false인 `checking`, 서버 권위의 sessions/windows/panes/layout, 요청 완료/취소, 종료 완료.
- `OutputEvent { subscription, sequence, target, kind, size, bytes }`: Resize, ResetBegin,
  ResetChunk, ResetEnd, Live. byte buffer는 수신측 소유 불변 복사본이며 UTF-8 코드포인트가
  배치/이벤트 경계를 넘을 수 있다. Kotlin에서 임의로 문자열 변환하지 않는다.

`RemoteWindow.index`(정수 창 번호), `RemotePane.title`(터미널 제목)을 상태 JSON에 포함한다.
Rust·Android 어댑터는 같은 계약을 사용한다. 제목·프로세스 변경 구독은 상태만 갱신하며,
선택 패널의 크기·모드가 그대로이면 출력 Reset과 세대 변경을 발생시키지 않는다.
표시 문구·폴백은 데스크톱/Kotlin 표시 모델에서 결정한다. [계층 표시](TMUX_WINDOW_SYNC.md#세션과-창-탐색)를 참고한다.

## 바이브 채널

Rust의 `Connection::vibe().overview(after, summary)`와 Android의 `NativeConnection.vibeOverview(after, summary)`는 버전이 달라진 경우에만 `VibeHostOverview`를 반환합니다.
처음에는 `after = 0`을 사용합니다. 버전은 연결 인스턴스별 값이므로 서로 다른 연결 사이에서 크기를 비교하지 않습니다.
`installed`는 이 앱이 SHA-256을 검증한 실행기를 시작했는지 나타냅니다. 일치하는 파일이 없으면 `runner`에 `installedVersion`(최초 설치는 빈 문자열, 확인 불가는 `?`), `bundledVersion`, `updateAvailable`, `installedNewer`, `canAutoUpdate`를 제공합니다. `installedNewer`이면 앱 업데이트를 안내하며, 사용자가 확인한 수동 설치(다운그레이드)만 허용합니다. `version`은 기존처럼 연결별 스냅샷 버전입니다. 자동 설치에는 `canAutoUpdate`와 기기 설정 `vibeRunnerAutoUpdate`(기본 false)가 모두 필요합니다. 실패 후 동일 연결에서 자동 요청을 반복하지 않습니다.

홈은 `summary = true`로 호스트별 프로젝트·요약·최근 이벤트를 약 5초마다 조회합니다. 선택한 호스트의 상세 구독은 약 900ms 간격입니다.
조회가 멈추면 전용 SSH exec 또는 Local 프로세스의 표준 입출력 채널을 정리합니다. 관리자와 진행 중인 작업은 호스트에 남습니다.

질문 알림은 화면 구독과 별개입니다. `Inbox::follow_vibe(host, client, settings, now)`와 `NativeAgentInbox.followVibe(host, connection, settings)`를 `tick` 직전에 호스트마다 호출합니다. 실행 중인 요청이 있고 `questions` 설정이 켜져 있으면 `true`를 반환하며, 호출하는 쪽은 그 연결을 유지합니다. 이때 화면 구독이 끝나도 채널을 닫지 않고 `questions` 요청으로 약 5초마다 `summaries`만 읽습니다. 화면용 스냅샷은 기존처럼 무효가 되므로 다시 열 때 새로 받습니다. 10초 동안 호출하지 않으면 구독이 끝납니다.
`summaries[].asks[]`는 답을 기다리는 항목의 `id`, `kind`, 요청한 `agent`이며 본문은 없습니다. `Notice.chat`이 있으면 `endpoint`는 호스트 ID이고 이벤트의 세션·pane은 비어 있습니다. 화면에 보이는 대화는 `chat_key(conversation)`으로 `tick`에 알립니다.

분할 화면에서 같은 호스트의 다른 대화가 보이면 `overview`와 함께 `Connection::vibe().preview(project, conversation, after)` 또는 `NativeConnection.vibePreview(project, conversation, after)`를 호출합니다. 기존 채널에서 한 주기에 최대 한 대화를 번갈아 읽고, 처리 중인 명령이 있으면 건너뜁니다. 4초 동안 갱신하지 않거나 연결 세대가 바뀌면 캐시를 비웁니다.
미리보기의 `version`은 그 대화의 다음 조회에서 `after`로만 사용합니다. 미리보기는 `connected = false`이고 `ack`가 비어 있습니다. 메시지·작업·승인·실행 상태와 `older`까지 그 대화의 화면에 필요한 값을 담고, 열려 있던 대화가 바뀌거나 새 페이지가 도착해도 이미 불러온 이전 페이지를 유지합니다. 열린 대화는 상세 구독이 읽으므로 따로 조회하지 않습니다. 전송·승인·저장에는 활성 그룹의 `overview`만 사용합니다.

- `projects`, `conversations`, `agents`는 설정과 모델 선택에 사용합니다. `messages`는 `events`와 진행 중인 메인 작업 결과를 조합합니다. 시각을 모르면 `time`은 null입니다. `events[]`와 `messages[]`의 `agent`·`model`은 그 항목을 실제로 만든 에이전트와 모델입니다. 이전 실행기가 모델을 남기지 않은 항목은 `model`이 빈 문자열입니다. 도구 항목의 `state`는 `running`, `done`, `failed`, `declined`, `stopped` 중 하나이고, CLI가 결과를 알리지 않았으면 빈 문자열입니다. `messages[]`에서는 작업이 끝난 `running`을 비우고, 승인이나 답변을 기다리면 `waiting`으로 바꿉니다. `older`가 참이면 더 앞선 이벤트를 요청할 수 있습니다.
- `agents[].config`는 호스트의 `AgentSetup` 검사 결과인 `configs[]`와 같은 형식입니다. 훅이 설치되어도 `active`가 참이고 `models`에 항목이 있어야 모델을 선택할 수 있습니다. 같은 계정에서 DGL 훅 설정이 바뀌면 해당 CLI의 이전 검사 결과는 무효가 됩니다.
- `imports`는 선택한 프로젝트가 다른 프로젝트의 구성을 가져올 때의 미리보기입니다. [구성 가져오기](#구성-가져오기)를 참고하세요.
- `checkingAgents`는 선택한 프로젝트에서 자동 확인 중인 CLI 목록입니다. 코어는 프로젝트 등록·세션 가져오기·직접 열기에만 `discover`를 추가합니다. 주기 조회, 홈 요약, 다른 탭 미리보기는 검사를 시작하지 않습니다. `busyAgent`는 사용자가 연결 확인, 훅 변경 또는 업데이트를 요청한 CLI를 가리킵니다.
- `usage`는 호스트 계정의 에이전트를 모두 담으며 홈 요약과 상세 조회에 같은 형식으로 들어갑니다. `limits[]`의 `window`는 `five_hour`, `seven_day`, `credits` 또는 `30d` 같은 기간, `used`는 사용한 비율(%), `resetsAt`은 Unix 시각(초) 또는 null, `scope`는 한도가 적용되는 모델군입니다. `sampled`는 마지막 확인 시각, `blocked`는 한도 도달 상태가 끝나는 시각이며 0이면 해당하지 않습니다. `blockedModels`가 비어 있으면 계정 전체에 적용됩니다. `chat`·`hours`·`week`는 이 호스트의 바이브 작업에서 쓴 토큰이고, 기록이 없으면 null입니다. `input`에는 `cached`가 포함됩니다. `checkingUsage`는 한도를 확인 중인 에이전트입니다.
- 에이전트가 바뀌면 종류가 `fallback`인 이벤트를 기록하고 `messages[].role=fallback`으로 전달합니다. 저장된 본문은 `from`, `to`, `reason`, `until`을 담은 JSON이며 코어가 조회할 때 번역합니다. 사용할 수 없는 역할을 요청에서 제외할 때도 같은 종류로 기록하며, 이때 본문은 `from`, `role`, `reason`입니다. `tasks[].profile`은 현재 담당, `tasks[].origin`은 처음 담당이고 바뀐 적이 없으면 null입니다.
- 사용자·모델의 `messages[].body`와 `tasks[].result`는 원문입니다. 코어가 두 필드에서 같은 방식으로 `blocks`와 `links`를 만듭니다. `text`는 굵게·기울임·인라인 코드를 구분하는 `spans`, `code`는 언어와 복사할 본문, `table`은 열의 정렬과 문자 폭 및 첫 행이 머리글인 `rows`를 담습니다. 블록이 비어 있으면 원문을 표시합니다. 도구 출력은 항상 원문입니다. `links`에는 프로젝트 상대 경로와, `PreviewFile`이 인식하는 전체 경로(`/`, `~/`, `file:`, 드라이브)가 들어갑니다. 이미지와 전체 경로는 `file` 요청 대신 `preview_link(프로젝트 경로, 링크)`가 돌려준 경로를 SFTP나 Local 미리보기로 읽습니다.
- 파일 동작은 코드 밖의 Markdown 링크에서 검증한 프로젝트 상대 경로만 제공합니다. 중복을 제외하고 본문마다 최대 16개입니다. 표가 64열 또는 본문 합계 4,096셀을 넘는 등 표시 한도를 넘으면 링크 없이 원문으로 표시합니다.
- 실행기는 진행 중인 메인 응답과 선택한 작업 결과를 처음부터 전송합니다. 그 외 작업은 8,192자를 넘으면 선택할 때까지 결과를 비웁니다. 코어는 연결 안에서 대화별로 선택한 작업 ID를 기억합니다. 다른 요청의 응답에도 해당 결과를 포함하도록 `resultTask`를 전달하며 명시적인 `task` 선택이 우선합니다.
- `summary = true`일 때 실행기는 호스트 전체에서 `stream`을 제외한 최근 이벤트를 최대 120건, 본문은 앞 240자까지 반환합니다. 긴 본문은 `truncated = true`로 표시합니다. 코어는 `homeEvents`에 이전 페이지와 이미 읽은 전체 본문을 유지하며 최신 범위를 갱신합니다. 비어 있어도 선택한 대화의 `events`나 `messages`를 홈에 표시하지 않습니다.
- 홈과 대화는 각각 `homeOlder`, `older`로 추가 조회 가능 여부를 알립니다. 코어는 같은 호스트 안에서 번호순으로 중복을 제거하고, 새 묶음과 이전 묶음 사이에 빈 구간이 생기면 그 경계부터 다시 읽습니다. 화면은 직접 페이지 번호를 지정하지 않습니다.
- 홈 이벤트의 `project`, `conversation`, `conversationName`은 해당 대화에서 가져옵니다. 보관 등으로 `summaries`에 없는 대화도 포함됩니다. `seq`는 호스트 안에서만 고유하므로 행의 키는 호스트 ID와 `seq`의 쌍입니다. 이동할 때는 그 호스트로 `snapshot`에 두 ID와 `latest = false`를 보냅니다.
- `summaries[]`의 `status`·`done`·`total`은 최신 요청 기준입니다. `reviews`는 대화 전체의 `review` 사본 수이며, 여기서 이전 요청의 `previousReviews`와 최신 요청의 자동 적용 중인 `applying`을 빼면 현재 검토할 사본 수입니다. `applied`는 최신 요청에서 적용된 사본 수입니다. `originalChanged`는 최신 요청에서 작업 사본 없이 끝난 쓰기 작업에 변경 파일 기록이 있을 때 참입니다. 홈 조회 시 Git을 실행하지 않습니다. 이전 실행기에 없는 새 필드는 각각 0과 false로 처리합니다.
- `tasks[].id`는 상세 조회·재배정·이벤트의 작업 ID입니다. `kind=work`인 작업의 `spec.id`와 `spec.depends`는 같은 `run`과 `round` 안에서만 대조합니다. `stage`는 선행 작업이 없으면 0, 있으면 가장 늦은 선행 단계에 1을 더한 값입니다. 같은 단계여도 권한이나 동시 실행 한도에 따라 시작 시각이 다를 수 있습니다.
- 역할별 작업이 실패하면 해당 작업은 `failed`가 되고 그 작업의 미응답 승인만 닫힙니다. 실패한 결과가 필요한 후속 작업은 직접·간접 의존 관계를 따라 `stopped`로 바뀝니다. 실행기의 `skipped=dependency_failed`는 클라이언트에서 번역한 생략 사유로 전달합니다. 독립 작업이나 자동 적용이 남아 있으면 요청은 `running`을 유지하고, 이후 최종 검토 없이 `failed`로 종료합니다. 사용자의 명시적 중지는 요청 전체에 적용됩니다.
- `spec`은 역할·목표·경로·완료 조건과 요청한 권한을 담습니다. 작업의 `access`는 실제 실행 시 적용할 읽기·쓰기 구분입니다. `wait`는 선행 작업(`depends`), 변경 검토(`review`), 쓰기 순서(`writer`), 동시 실행 한도(`slots`), 계획 승인(`approval`), 도구 권한(`permission`) 또는 질문(`question`) 대기를 나타냅니다. `crew`는 협업 단계 3에서 CLI가 이 작업 안에 실행 중인 하위 에이전트 수입니다.
- `progress`는 활성 대화의 상세 조회에서 코어가 계산합니다. `phase`는 번역 키, `agents`는 담당 에이전트와 모델을 `Claude · opus` 형식으로 이은 이름, `detail`은 작업 수·응답 글자 수·최근 도구 등을 조합한 한 줄입니다. `started`는 마지막 사용자 요청의 Unix 시각(초)이며 모르면 null입니다. `deadline`이 있으면 경과 시간 대신 호스트와의 시각 차이를 보정한 이 Unix 시각(초)까지의 남은 시간을 표시합니다. `detail`에는 가장 가까운 만료 시점의 동작을 먼저 표시합니다. `animated`는 전송·실행 또는 중지가 진행 중일 때 참입니다. 질문·승인을 기다리는 작업은 실행 수에서 제외합니다. 종료·연결 단절·홈 요약에서는 `progress`가 null이고, 대화 기록에 진행 행을 저장하지 않습니다.
- 실행기는 열린 턴에서 10분 넘게 출력이 없는 실행 중 작업에 `quiet`를 붙입니다. `since`는 마지막 출력의 Unix 시각(초), `tool`은 도구나 하위 에이전트의 실행 여부, `alive`는 최근 5분 안에 계정 한도 요청에 답했는지이며 확인할 수 없으면 null입니다. 질문·승인 대기 중에는 보내지 않습니다. 코어는 이를 `progress`에 반영하고 클라이언트에는 `quiet`를 따로 전달하지 않습니다. 실행 중인 도구가 없거나 `alive=false`이면 `phase`가 `vibe.no_response`, `started`가 `since`입니다. 그 밖에는 `detail`에만 안내합니다. 실행기는 이 값으로 작업을 끝내지 않습니다.
- 실행기는 승인·질문마다 30분의 응답 기한을 저장합니다. 선행 작업의 변경 적용만 남아 후속 작업이 막히면 요청을 `waiting`으로 두고 30분 기한을 설정합니다. 요약의 `asks[].kind=review`는 사본 ID를 가리킵니다. 이 경우 `decide` 대신 변경 검토 화면에서 적용합니다.
- 실행기의 `decision`은 가장 가까운 기한과 만료 시 동작(`apply`, `stop`, `approve`, `decline`)을 코어에 전달합니다. [요청에 저장된 YOLO 설정](VIBE.md#승인과-변경-검토-제한-시간)을 따릅니다. 자동 승인·거절 메시지는 `state=timeout`으로 구분합니다. 자동 승인 후 실제 변경 적용은 별도로 검증합니다.
- 에이전트끼리 주고받은 내용은 `messages[].role`이 `delegate`(작업 지시), `report`(결과 보고), `discuss`(토론 안건), `statement`(의견·답변)인 메시지입니다. `agent`는 보낸 쪽이고 `exchange`에 받는 쪽 `peer`, 작업 이름 `name`, 역할 `role`, 완료 조건 `done`, 선행 작업 `depends`, 발언 차례 `turn`(1 의견, 2 답변), 참여자 `members[]`(`role`, `agent`)를 담습니다. `excerpt`는 긴 본문의 미리보기이며 비어 있으면 본문을 그대로 표시합니다. `task`는 관련 작업 ID입니다. 다른 메시지의 `exchange`는 null입니다.
- 토론 발언은 `kind=work`인 읽기 작업이며 `spec.turn`이 1 이상입니다. `role=plan`의 본문은 나눈 작업 수이고, 0이면 메인 에이전트가 직접 처리한다는 뜻입니다. 코어가 조회할 때 번역합니다.
- 실행 중에 추가한 메시지는 `messages[].role=note`이고 `state`는 `queued`, `sending`, `sent`, `unsent`(중지·실패로 전달되지 않음), `unsure`(전달 여부를 알 수 없음)입니다. `/btw` 질문은 `aside`(`queued`, `running`, `done`, `failed`), 그 답은 `reply`이며 `exchange.question`에 질문의 앞부분 240자를 담습니다. 실패한 `reply`는 `state=failed`이고 본문은 번역한 오류입니다. 연결이 끊기면 대기·실행 상태를 표시하지 않습니다.
- 플랜 모드의 계획은 `kind=propose`인 작업이 쓰고 `assistant` 메시지로 남습니다. 승인은 `approvals[].kind=proposal`이며, 호스트가 보낸 변경 파일 목록을 코어가 조회할 때 번역한 문장으로 바꿉니다.
- `approvals`의 종류·ID·리비전으로 질문, 계획, 한도, 작업 전 계획과 도구 요청을 구분합니다. `workspaces`는 작업별 기준 커밋과 패치 지문을 전달합니다.
- `workspaces[].status`는 `apply` 요청 없이도 `review`에서 `applied`로 바뀔 수 있습니다. 실행기가 사본의 전체 변경이 이미 원본에 있음을 확인한 경우이며 [자동 적용 설정과 무관합니다](VIBE.md#이미-원본에-반영된-변경). 사본마다 따로 바뀌므로 여러 사본이 한 번에 바뀐다고 가정하지 않습니다. 별도 이벤트나 필드는 없고 `summaries[].reviews`, 후속 작업의 `wait`와 자동 보관 조건이 다음 조회부터 이 상태를 따릅니다. `run`·`tasks`의 상태와 `conversation.revision`은 그대로입니다. 이후 도착한 `apply`는 두 번 적용하지 않고 `stale`로 거절합니다. 확인이 끝나기 전에 접수해 검사 중이던 `apply`는 성공으로 끝납니다.
- 이 확인은 요청에 응답한 뒤 별도 스레드에서 실행하므로 조회를 막지 않습니다. 검토 중인 사본이 있을 때만 5초 이상 간격으로 살피고, 직전 확인이 오래 걸렸으면 간격을 60초까지 늘립니다. 변경 대상 파일이 직전 확인과 같으면 Git을 실행하지 않으며 10분마다 전체를 다시 검사합니다. 확증할 수 없는 사본은 5초부터 두 배씩, 최대 10분 간격으로 재시도합니다. DB 쓰기 잠금은 대상 파일의 상태를 다시 대조하고 행을 바꿀 때만 잡습니다.
- `kind=question`은 읽을 수 있는 `body`와 선택적 `form`을 보냅니다. `form`에는 질문 `question`, 제목 `header`, 선택지 `options[]`(`label`, `description`, `recommended`), 복수 선택 `multiple`, 직접 입력 `custom`, 1부터 세는 순서 `index`와 전체 항목 수 `total`이 있습니다. 묶음 질문도 항목마다 별도 승인 ID를 발급합니다.
- `messages[].role`이 `user`, `note`, `aside`, `answer`, `approved`, `declined`이면 사용자 입력 또는 결정입니다. `agent`는 작업을 담당한 CLI로 유지합니다. 코어는 대화와 로그를 조회할 때만 빈 `approved`·`declined` 본문을 번역합니다. 사용자가 입력한 답변과 호스트에 저장한 이벤트는 그대로 둡니다.
- 실행 실패는 `messages[].role=failed`로 표시합니다. 코어는 조회할 때만 실행기의 오류 코드를 번역해 `body`에 담습니다. Markdown과 파일 링크는 만들지 않습니다. `events`·`homeEvents`의 `kind=failed`, `tasks[].error`, `agents[].error`도 같은 번역을 사용합니다.
- `detail`은 요청에 따라 폴더 목록, `document`, Git 변경량·하위 모듈 또는 diff 행을 담습니다. 파일 리비전과 패치 지문은 별개입니다. 줄 번호가 없는 diff 행은 해당 쪽의 번호가 null입니다.

`Connection::vibe_request(version, input)`과 `NativeConnection.vibeRequest(version, command)`는 이름이 있는 요청 하나를 접수하고 ID를 반환합니다. Android의 두 메서드는 JSON 문자열을 주고받습니다.
현재 스냅샷의 연결 세대, 버전과 실행 가능 상태를 검사합니다. 탭을 닫으면 종료 처리가 끝나기 전에도 요청을 거절합니다.
홈 요약이 보관하는 이전 대화 정보로는 저장·승인·전송을 할 수 없습니다. `snapshot`으로 대상을 선택하면 후속 명령의 프로젝트와 대화, 설정 리비전은 코어가 정합니다.

| 요청 | 주요 입력과 동작 |
|---|---|
| `install` | 선택한 호스트의 상세 구독에서 `confirmed=true`로 실행기 설치 또는 재설치. 자동 업데이트일 때만 `automatic=true`를 추가. 코어가 확인한 대상과 기존 버전을 사용하며, 설치 후 스냅샷의 `ack`로 확인 |
| `snapshot` · `older` · `task` | 프로젝트 ID와 대화 ID 또는 `latest`, 이전 이벤트 묶음, 작업 ID로 상세 결과 조회 |
| `homeOlder` | 현재 홈 구독의 이전 미리보기 최대 120건 조회 |
| `homeBody` | 해당 호스트의 잘린 미리보기 번호 `seqs` 1~120개를 받아 본문 반환. 첫 항목을 포함한 뒤 본문 합계가 512,000바이트를 넘기 전에 끊고 남은 번호는 다음 조회에서 처리 |
| `folders` | 프로젝트 등록 전 호스트의 폴더 한 단계 조회. `path`가 빈 문자열이면 계정 홈에서 시작하고 `page`는 0부터 시작 |
| `sessionFolder` | 현재 목록의 tmux 세션 ID `session`과 이름 `name`으로 활성 pane의 작업 폴더와 Git 루트 조회 |
| `importSession` | 조회 ID `preview`, 확인한 `path`, `confirmed=true`로 기존 프로젝트의 최근 대화를 열거나 새 프로젝트 등록 |
| `register` | 직접 입력하거나 선택한 호스트 폴더 경로를 `text`로 전달. 실행기가 폴더의 실제 경로를 확인한 뒤 등록 |
| `probe` · `hook` · `update` | `agent`로 선택한 CLI를 검사. 훅 변경에는 해당 CLI의 검사에서 받은 `token`과 설치 여부 `install`이 필요하며, 훅 변경과 CLI 업데이트에는 `confirmed=true`가 필요. 설치 시 `config.status_collection.supported=true`이면 `detailed`(불리언)로 상세 수집 여부를 지정할 수 있다. 생략하면 기존 설정을 유지한다 |
| `references` | 추가 입력 없이 선택한 프로젝트의 일반 파일 상대 경로 목록 조회. 이름·경로 검색과 초안 편집은 클라이언트가 수행 |
| `archivedChats` | 홈·상세 구독에서 같은 호스트의 프로젝트 ID `project`로 [보관 목록](#대화-보관)을 한 번 조회 |
| `archive` | 상세 조회에서 선택한 대화의 보관 상태 전환. 추가 입력 없이 현재 `conversationRevision`으로 보관 또는 복구 |
| `autoArchive` | 상세 조회에서 선택한 프로젝트의 자동 보관 기간 `days` 변경. 정수 0은 꺼짐, 1~15는 일수 |
| `yoloCap` | 상세 조회에서 선택한 프로젝트의 YOLO 작업 상한 변경. `mode`(`warn`·`block`·`off`)와 `tasks`(정수 16~512)를 함께 전달. 실행기가 이 설정을 모르면 `NotReady` |
| `send` | 메시지 `text`와 첫 전송용 선택값 `initial`, 권한 모드 `yolo`, 계획만 쓰고 멈출지 정하는 `plan`. 실행 중이면 진행 중인 요청에 추가 |
| `send`의 `/btw 질문` | 코어가 `aside` 요청으로 바꾸고 `yolo`와 `plan`을 뺌. 기존 대화에서만 사용하며 질문은 8,192자까지 |
| `stop` | 중지할 실행 ID `run` |
| `restart` | 확인창을 연 시점의 실행 ID `run`과 `confirmed=true`. 대화 리비전이 같고 그 실행이 최신이며 `failed` 또는 `stopped`인 경우에만 허용. `send`처럼 `yolo`를 받음 |
| `model` · `orchestrate` | `picker=main`은 프로젝트 기본 모델, `picker=chat`과 `orchestrate`는 기존 대화의 모델과 협업 단계 `level`(0~3) 변경 |
| `model` · `picker=add` 또는 `picker=role:<이름>` | 추가는 새 이름 `text`와 `profile`을 함께 저장. 변경은 기존 역할의 모델과 추론 수준만 교체. 이름은 중복 없이 한 줄 1~48자, 역할은 최대 32개 |
| `renameRole` · `rolePrompt` · `removeRole` | 기존 이름 `role`을 지정. 이름 변경과 지침 편집은 새 값 `text`를 전달. 지침은 한 줄 최대 256자이며 빈 값으로 지움. 역할 삭제에는 `confirmed=true` 필요 |
| `collaborate` | 프로젝트 기본 협업 단계 `level`(0~3). 프로젝트 설정의 `orchestrate`(1·2), `discuss`(2), `native`(3)로 저장. 메인 에이전트가 지원하지 않는 3도 저장할 수 있으며 0처럼 작동 |
| `importSettings` | [구성 가져오기](#구성-가져오기). 원본 프로젝트 ID `source`, 확인한 미리보기의 `token`, `confirmed=true` |
| `usage` | 추가 입력 없이 남은 한도를 다시 확인. 홈 요약에서도 사용할 수 있고 `busy`와 `ack`를 바꾸지 않음. 처리 중인 요청이 있으면 접수하지 않음 |
| `model` · `picker=fallback` | 프로젝트의 대체 에이전트 목록 끝에 `profile` 추가. 이미 있으면 끝으로 이동. 최대 8개 |
| `raiseFallback` · `removeFallback` | 대체 에이전트 목록의 0부터 시작하는 위치 `index`를 한 칸 올리거나 제거 |
| `model` · `picker=task:<id>` | 제안된 작업의 ID, `profile`, 모델 선택을 열 때 본 계획·한도 승인 `approval`과 `revision`을 확인하고 `assign`으로 변환 |
| `decide` · `revise` | 승인 ID·리비전과 수락 여부, 질문 답변 또는 계획 수정 요청. `proposal`을 수락하면 같은 실행에서 작업을 시작 |
| `file` · `save` | 프로젝트 상대 경로 `name`, 저장 시 `revision`, `text`, `bom`, `newline` |
| `git` · `diff` · `apply` | 원본이나 격리 작업 조회, 파일별 비교, 적용 시 `workspace`·`digest`·`confirmed` |

대화 ID가 비어 있는 `send`에만 `initial`을 보낼 수 있습니다. 사용자가 직접 선택한 `profile`(문자열 `agent`, `model`, `effort`)과 협업 단계 `orchestrate`(0~3) 중 하나 이상을 담습니다. 두 항목 모두 기본값을 따르면 `initial`을 생략합니다.
코어가 활성 모델과 추론 수준을 확인합니다. 호스트는 프로젝트 리비전을 검사하고 대화 생성·설정·첫 실행 등록을 한 트랜잭션으로 처리합니다. 검사에 실패하면 빈 대화가 남지 않습니다.

`decide`로 질문에 답할 때는 표시한 `approval`과 `revision`을 함께 보냅니다. `form`이 있으면 `answer: {"selected":[0,2]}`처럼 0부터 세는 선택지 번호를 보냅니다. 직접 입력이 허용되면 `answer: {"text":"…"}`도 가능합니다. 코어와 호스트에서 선택 범위·중복·개수·직접 입력 허용 여부를 확인합니다. 기존 클라이언트의 `answer: true`와 `text` 조합은 코어가 문자열로 전달합니다. `form`이 없으면 이 방식을 사용하세요. 거절은 `answer: false`입니다. 답변 기록에는 사용자가 선택한 문구가 남습니다. 계획 제출이나 질문 답변은 `proposal`의 실행 승인을 대신할 수 없습니다.

`yolo`(불리언)는 `send`와 `restart`에만 보낼 수 있습니다. `true`는 CLI의 승인 우회 모드, `false`나 생략은 자동 허용 모드입니다. 호스트는 값을 실행별로 저장하며 `revise`로 만든 실행도 이어받습니다. 클라이언트는 기기 설정 `vibeYolo`를 전송 직전에 붙입니다. 이 설정이 없으면 첫 설정을 마치지 않은 상태입니다. 선택한 모드로 실행하지 못하면 종류가 `mode`인 이벤트에 실제 모드를 기록합니다.

`plan=true`는 실행 중이 아닐 때 `send`에만 보낼 수 있습니다. 실행 중에 보낸 `send`는 `stopping` 상태와 하위 모듈 대상 `target`을 거절합니다. 응답을 받는 동안 스냅샷 버전이 계속 바뀌므로 `project`와 `conversation`을 함께 보내면 현재 대화와 같을 때 최근 16개 버전까지 접수합니다. `stop`도 `run`이 현재 실행과 같으면 같은 범위를 허용합니다. 두 경우 모두 연결 세대는 그대로 검사합니다. 메시지가 도착하기 전에 실행이 끝났다면 호스트는 다음 요청으로 시작합니다.

재배정할 때마다 해당 승인의 리비전이 올라갑니다. 이전 리비전으로 배정·승인·수정할 수 없습니다. `revise`는 이전 승인을 종료하고 같은 요청의 설정과 완료 작업 수, 추가 메시지를 이어받은 새 실행을 생성합니다. `proposal`은 같은 실행에서 계획을 다시 쓰고 새 승인 ID를 발급합니다. 새 계획에 승인이 필요하면 별도 ID가 발급됩니다. 두 클라이언트는 새 실행에서 사라진 작업의 선택과 연동된 로그 필터를 해제합니다.

실행기는 CLI 요청 ID와 응답 ID를 방향별로 구분합니다. 같은 요청의 반복은 무시하고 같은 ID로 다른 요청이 오면 중단합니다. 식별자가 있는 스트림 이벤트와 도구 시작은 한 번만 반영합니다. ID가 없는 텍스트 조각은 같은 내용이 연속될 수 있어 수신 순서를 유지합니다.
작업 프로세스는 기동 토큰을 한 번만 교체합니다. 진행 상태·도구 기록·승인·세션·완료 결과를 쓸 때마다 같은 트랜잭션에서 작업 토큰과 실행 상태를 확인합니다. 관리자가 바뀌어도 살아 있는 작업은 유지되며, 마지막 상태 갱신 이후 90초가 지난 작업은 다음 스케줄링에서 중단으로 처리합니다.

등록용 폴더 선택기는 현재 요청 ID와 `folders.id`가 일치할 때만 결과를 사용합니다. `loading`과 `failed`가 모두 거짓이면 현재 경로 `path`, 상위 경로 `parent`, 하위 폴더 `entries`(이름과 절대 경로)를 표시합니다. 루트에서는 상위 경로가 비어 있습니다. 한 페이지에 최대 100개를 반환하며 다음 페이지가 있으면 `more`가 참입니다. 이 조회는 프로젝트 선택, `detail`, `busy`, `ack`를 바꾸지 않습니다.

`sessionFolder`도 같은 조회 ID와 상태 필드를 사용합니다. `folders.path`는 실제 작업 폴더이고 `folders.tmux.root`는 Git 루트 또는 빈 문자열입니다. 코어는 현재 연결의 마지막 조회에서 받은 두 경로 중 하나만 허용하며 호스트에서 세션 ID·이름, 생성 시각, pane ID·PID와 경로를 다시 대조합니다. 클라이언트는 같은 연결 세대에서 `importSession`의 `ack`와 선택된 프로젝트 경로가 모두 맞으면 해당 세션의 탭을 활성화하거나 연결합니다.

파일 참조 조회는 `references.id`가 접수 ID와 같은 경우에만 `loading`, `failed`, `paths`, `truncated`를 사용합니다. 실행기는 폴더와 파일을 합해 최대 20,000개, 파일 경로 합계 UTF-8 1 MiB까지 탐색하며 한도에 도달하거나 폴더를 읽지 못하면 부분 목록임을 알립니다. 대화의 `busy`, `ack`, 파일 탐색기의 `detail`은 유지합니다. 프로젝트·대화 전환, 홈 이동과 연결 세대 변경 시 기존 결과를 버립니다.

홈 전용 조회는 `homeLoading`과 `homeError`로 상태를 전달합니다. 선택한 대화와 `ack`, 요약 조회 주기를 유지하며 호스트에 검색어나 필터를 보내지 않습니다.
실행기는 ID가 있는 요청의 성공·오류 응답에 `requestId`를 돌려줍니다. 코어는 같은 연결 세대에서 요청 ID와 응답 ID가 일치하는지 확인합니다. 저장은 프로젝트·파일명·본문과 새 리비전도 확인합니다.
클라이언트는 변경 요청의 접수 ID가 이후 스냅샷의 `ack`와 일치할 때만 처리를 확정합니다. 연결이 끊기면 기존 `ack`를 지웁니다. 다른 탭으로 넘어가면 버전을 0부터 다시 조회하고 필요한 프로젝트·대화 선택만 복원합니다.

호스트는 변경 요청 ID와 본문 지문을 기록해 중복 실행을 막습니다. 저장·격리 변경 적용·서브모듈 체크아웃은 파일을 바꾸기 전에 ID를 먼저 DB에 확정하고, 쓰기 잠금을 다시 잡은 뒤 조건을 검사합니다.
동일한 ID와 본문으로 다시 조회하면 기록된 결과를 사용합니다. 결과 기록이 없으면 `uncertain`, 같은 ID로 본문을 바꾸면 `stale`입니다.
오류·연결 종료로 결과를 확인할 수 없으면 자동 재전송하지 않습니다. 미전송 내용과 미저장 코드는 화면의 메모리에 유지합니다.
대화와 입력 내용은 일반 상태 JSON, 완료 큐, 설정 내보내기에 포함되지 않습니다. [새 대화 초안의 보호 저장](SECURITY.md#새-대화-초안의-보호-저장)은 기기별 선택 사항이며 호스트 조회나 전송을 발생시키지 않습니다. 프로젝트 터미널은 기존 세션 생성·선택 경로를 사용합니다.

### 대화 보관

상세 스냅샷의 `conversations[]`에는 보관된 대화도 포함됩니다. 일반 목록에는 `archived=0`인 행만 표시합니다. 홈 `summaries[]`와 `snapshot`의 `latest=true`도 보관된 대화를 제외합니다. 새 대화 입력창을 열 때는 `conversation=""`, `latest=false`를 지정합니다.

`conversations[]`와 `archivedChats.conversations[]`의 행은 모두 `VibeConversation`입니다. `status`는 가장 최근 요청의 상태이고, `lastCompletedAt`은 **가장 최근에 성공한 요청**(`run.status='done'`)의 종료 시각(`run_timing.ended`)입니다. 이후 요청이 진행 중이거나 실패·중지돼도 이전 성공 시각을 유지합니다.

`lastCompletedAt`은 소수 초를 포함할 수 있는 Unix 초입니다. Rust는 `last_completed_at: Option<f64>`, Kotlin은 `lastCompletedAt: Double?`로 읽고 표시할 때 기기의 현지 시각으로 변환합니다. 성공 기록이 없거나 마지막 성공의 종료 시각이 유효하지 않으면 호스트는 `null`을 반환합니다. 구버전에서 필드가 빠진 경우도 미상으로 처리합니다. 더 오래된 성공 시각, 최근 이벤트나 대화 수정 시각으로 대체하지 않습니다.

#### 보관 목록의 독립 조회

1. 홈(`summary=true`) 또는 상세(`summary=false`)에서 해당 호스트의 `overview` 구독을 유지합니다. 최신 `version`으로 `{"op":"archivedChats","project":"p"}` 두 필드만 보냅니다. `p`는 같은 호스트의 `projects[].id` 중 하나입니다. 현재 선택과 무관하게 조회할 수 있으며 먼저 `snapshot`을 보낼 필요가 없습니다.
2. 코어는 `id`를 붙여 호스트에 보냅니다. 이 조회는 현재 프로젝트·대화, 메시지, 편집기, 작업 선택, `busy`와 전송 확인용 `ack`를 바꾸지 않습니다. 클라이언트도 조회 ID를 별도로 보관합니다. 다른 명령이 대기 중이거나 `busy=true`이면 조회를 접수하지 않습니다(`NotReady`).
3. 같은 연결 세대의 `overview.archivedChats`(Rust `archived_chats: Option<VibeArchivedChats>`, Kotlin `archivedChats: VibeArchivedChats?`)에서 `id`와 `project`가 모두 요청과 일치할 때만 결과를 사용합니다. `loading=true`이면 대기 중입니다. 호스트 응답에 오류가 있거나 `installed=true`, 일치하는 `requestId`·`project`, 유효한 `conversations` 배열 중 하나라도 확인할 수 없으면 해당 조회만 `failed=true`가 됩니다. 각 행은 비어 있지 않은 `id`와 `archived=1`을 가져야 합니다. 두 상태가 모두 거짓이면 빈 배열도 성공입니다.
4. 연결마다 가장 최근 조회 한 건만 유지하고 이전 요청의 늦은 응답은 버립니다. 구독 만료, 홈과 상세 구독 전환, 연결 세대 변경, 대상 프로젝트 제거 시 결과를 비웁니다. 대기 중인 조회가 다른 명령으로 교체되거나 같은 프로젝트의 `archive`·`delete`가 반영될 때도 비웁니다. 목록은 한 번 조회한 결과이므로 최신 목록이 필요하면 다시 요청합니다.

목록에서 대화를 열 때는 `{"op":"snapshot","project":"p","conversation":"c","latest":false}`로 상세 조회하고 `ack`와 두 ID를 확인합니다. `archived=1`이면 일반 전송, 실행 중 추가 메시지, `/btw`, 재시작, 승인·수정·작업 재배정을 거절합니다. 복구하려면 현재 상세 조회의 `version`으로 `{"op":"archive"}`를 보내고 새 `ack`와 `archived=0`을 확인합니다. 목록의 리비전으로 직접 실행하거나 복구하지 않습니다.

#### YOLO 작업 상한

`projects[].settings.yoloCap`은 `{"mode":"warn","tasks":48}` 형태이며 이 값이 기본값입니다. 호스트는 `project.yoloCap`에 따로 저장하고, 이 필드를 모르는 클라이언트가 설정을 저장해도 유지합니다. Rust의 `VibeProject::yolo_cap()`과 Kotlin의 `VibeProject.yoloCap`은 이전 실행기처럼 필드가 없으면 `None`/`null`을 반환하며, 이때 화면에서 설정을 숨깁니다.

호스트는 요청을 받을 때 값을 실행 설정에 고정합니다. YOLO 실행의 누적 작업 수가 `tasks`를 넘으면 `limit` 승인의 본문에 `cap`을 더합니다. `block`이면 시간이 만료될 때 거절해 실행을 중지하며 `decision.action`은 `decline`입니다. `warn`은 승인하며 `approve`입니다. 만료로 처리한 `approved`·`declined` 이벤트의 본문에는 넘은 상한이 숫자로 들어가며 코어가 문장으로 바꿉니다.

#### 자동 보관 기간과 기준 시각

`projects[].settings.autoArchiveDays`는 프로젝트별 정수입니다. 0은 꺼짐(기본값), 1~15는 일수입니다. Rust의 `VibeProject::auto_archive_days()`와 Kotlin의 `VibeProject.autoArchiveDays`는 필드가 없으면 0을 반환합니다. 켤 때 제시하는 7일은 화면의 초기 선택값입니다. 호스트는 기간을 `project.archiveDays`에 따로 저장하며 다른 설정을 변경하거나 구성을 가져와도 유지합니다.

설정창을 열거나 취소할 때는 프로젝트를 전환하지 않습니다. 변경을 저장할 때 대상 프로젝트가 열려 있지 않으면 `snapshot`으로 열고 프로젝트 ID를 확인합니다. 최신 상세 `version`으로 `{"op":"autoArchive","days":7}`처럼 두 필드만 보냅니다. 코어는 0~15 범위의 정수만 받아 선택한 프로젝트의 전체 설정에서 이 값만 바꾸고 `op=settings`, `projectRevision`과 함께 보냅니다. 응답의 `ack`가 접수 ID와 일치하고 프로젝트 ID와 반영된 일수도 맞아야 저장을 확정합니다.

호스트 실행기는 시작할 때 한 번 확인합니다. 이후에는 요청에 응답한 뒤 직전 확인에서 60초 이상 지났을 때만 다시 확인합니다. 최신 요청이 `done`이고 종료 시각이 알려진 미보관 대화에 다음 기준을 적용합니다.

- 자동 보관을 켤 때(0 → 1~15) `project.archiveSince`를 현재 시각으로 설정합니다. 끄면 이 값을 비우고, 다시 켜면 새 유예 기간이 시작됩니다. 보관한 대화를 수동으로 복구할 때는 `conversation.restored`를 갱신합니다.
- 완료 시각, 활성화 시각, 수동 복구 시각(있는 경우) 중 가장 늦은 시각부터 `autoArchiveDays × 86,400`초가 지나면 보관 대상입니다. **켜진 상태에서 일수만 변경할 때는 세 시각을 유지하고 새 일수를 적용합니다.** 활성화 시각이 없으면 보관하지 않습니다.
- 진행·대기·중지 중인 실행, 미응답 승인·질문, `clean`·`applied` 외 상태의 작업 사본 또는 대기·실행 중인 `/btw`가 있으면 제외합니다. 쓰기 잠금 안에서 조건을 다시 확인하고 보관 시 `conversation.revision`을 1 올립니다.

### 구성 가져오기

같은 호스트 계정의 다른 프로젝트에서 메인 에이전트, 역할과 추가 지침, 대체 에이전트와 순서, 기본 협업 단계를 한 번 복사합니다. 코어가 상세 스냅샷의 `projects[].settings`를 비교해 미리보기를 만들고, 적용할 때 기존 `settings` 저장 요청으로 바꿉니다. 호스트에 추가로 조회하지 않습니다.

`settings.roles[이름]`은 모델 정보와 선택 항목인 `prompt`를 담습니다. 지침도 구성 비교와 토큰 계산에 포함합니다. 실행기는 요청 시작 시점의 설정에서 해당 역할의 지침만 작업·토론 입력의 `rolePrompt`에 넣습니다. 모델 선택 요청의 `profile`과 작업의 `profile`에는 지침이 들어가지 않습니다.

`imports[]`는 상세 조회에서만 채웁니다. 홈 요약, 연결 단절과 탭 미리보기에서는 비어 있습니다. 선택한 프로젝트 자신과 메인 에이전트가 없는 프로젝트는 제외합니다. 스냅샷은 호스트 계정별이므로 다른 호스트의 프로젝트는 들어가지 않습니다.

| 필드 | 뜻 |
|---|---|
| `project` · `name` · `path` | 원본 프로젝트. 이름이 같을 수 있으므로 경로도 표시 |
| `token` | 비교한 양쪽 구성의 지문. 복사하지 않는 설정이나 새 대화 때문에 리비전만 바뀌면 유지 |
| `ready` | 바뀌는 항목이 있고 새 모델을 모두 사용할 수 있으면 참 |
| `notice` | `ready=false`인 이유를 번역한 문장. 적용할 수 있으면 빈 문자열 |
| `items[].kind` · `name` | `main`, `role`(이름은 역할), `fallback`(이름은 1부터 시작하는 순서), `level` |
| `items[].state` | `added`, `changed`, `removed`, `kept`. 표시 문구의 키는 `vibe.import_` 뒤에 이 값을 붙인 이름 |
| `items[].current` · `next` | `agent`·`model`·`effort`를 담은 프로필 또는 null. `level`에서는 0~3의 숫자 |
| `items[].error` | 이 모델을 사용할 수 없는 이유를 번역한 문장. 문제가 없으면 빈 문자열 |

`{"op":"importSettings","source":<project>,"token":<token>,"confirmed":true}`를 최신 `version`으로 보냅니다. 코어는 미리보기를 다시 계산하고 다음 오류면 요청을 보내지 않습니다.

| 오류 | 원인 |
|---|---|
| `StaleGeneration` | 확인한 뒤 원본이나 대상의 구성, 대상 프로젝트, 스냅샷 버전 또는 연결이 바뀜 |
| `NotReady` | 사용할 수 없는 모델이 있거나 바뀌는 항목이 없음. 다른 요청을 처리 중이거나 연결되지 않은 경우도 같음 |
| `InvalidArgument` | 원본이 자기 자신, 다른 호스트의 프로젝트 또는 메인 에이전트가 없는 프로젝트이거나 `confirmed`가 없음 |

호스트는 대상 프로젝트의 리비전과 새 모델을 다시 검사하고 한 트랜잭션으로 저장합니다. 거절하면 `error`에 이유가 표시되고 설정은 하나도 바뀌지 않습니다. 다른 저장과 같이 접수한 ID가 `ack`와 일치해야 완료입니다. 대상에 이미 있던 선택은 다시 검사하지 않습니다. 마지막 스냅샷 이후 원본이 바뀐 경우에는 사용자가 확인한 내용을 저장합니다.

## 제목 갱신 표시 상태

`Connection::set_title_updates_enabled(bool)`와 UniFFI의 같은 메서드는 제목 빠른 조회를 켜고 끈다.
기본값은 false이며 설정·상태 JSON·동기화에는 저장하지 않는다. 출력 구독과 별개인 표시 신호다.
데스크톱은 전면 창의 각 그룹에서 선택된 연결을, Android는 앱 전면 상태와 실제 표시 연결 집합을 전달한다.
Android 어댑터는 네이티브 연결을 다시 만들 때도 최신 값을 적용한다.

활성 pane의 라이브 출력에서 조각난 OSC 0/2(BEL/ST 종료)를 감지하되 출력 바이트는 변경하지 않는다.
첫 신호는 즉시 `display-message`로 해당 pane 제목만 조회하고, 이후 조회 시작은 연결당 최소 500ms 간격·동시 1건이다.
대기 중 신호는 합치며 조회 중 들어온 마지막 신호도 후속 조회에 반영한다. 신호가 없으면 추가 타이머·통신을 만들지 않는다.
기존 전체 pane 조회를 시작하기 전에 관측한 신호는 그 조회로 처리한다. 조회 도중 새 신호는 보수적으로 남긴다.
표시값은 tmux의 실제 제목이며 전체 목록과 같은 인용·제어 문자 처리를 사용한다.
제목이 달라진 경우에만 해당 제목과 상태 sequence를 바꾸며 입력 대상·연결 단계·화면 snapshot은 바꾸지 않는다.

숨김·대상/연결 세대 변경은 감지 조각과 대기 신호를 폐기한다. 응답 적용 전 표시 revision·연결/pane 세대를 다시 확인한다.
이미 보낸 명령은 응답까지 읽고 오래된 결과만 버려 Control Mode 응답 순서를 보존한다.
조회 대상 소실은 기존 목록 갱신으로, 통신 단절은 기존 복구 경로로 처리한다.
숨김·백그라운드와 누락 보완은 기존 tmux 1초 format 구독을 사용한다. 원격 훅·설정·새 의존성은 추가하지 않는다.

## tmux 버퍼 클립보드 복사

`Connection::set_paste_buffer_sync_enabled(bool)`는 tmux paste buffer 복사를 켜고 끈다. 기본값은 false이며
설정 저장·상태 JSON·동기화·UniFFI에 포함하지 않는다. 데스크톱은 설정이 켜져 있고 DGL 창이 활성일 때 tmux 서버(호스트 키 또는
주소·포트와 사용자)마다 `Ready`인 첫 연결 하나에만 켠다. 서버의 모든 Control Mode 클라이언트가 같은 알림을 받기 때문이다.
켜진 동안 tmux 3.4 이상(psmux 제외)의 `%paste-buffer-changed`는 마지막 버퍼 이름만 기록한다. 응답 대기 중에도 오는 알림이므로
그 자리에서 명령을 보내지 않는다. actor가 연결당 동시 1건을 요청하면 actor 옆의 별도 작업이 exec 채널에서
`tmux save-buffer -b <이름> -`를 실행한다. russh는 채널마다 메시지를 한 칸씩만 쌓으므로 actor가 응답을 기다리는 동안에도
그 채널을 계속 읽어야 세션 전체가 멈추지 않는다. Control Mode 응답에 버퍼 바이트를 싣지 않으므로 프레이밍과 응답 순서에
영향이 없고 입력 처리도 기다리지 않는다. 출력이 1 MiB를 넘으면 채널을 닫아 나머지를 받지 않는다.
확인 중이거나 `Ready`가 아니면 기록한 이름을 남겨 두었다가 다음 차례에 가져온다.
종료 코드 0·비어 있지 않음·1 MiB(`MAX_CLIPBOARD_TEXT`) 이하·UTF-8을 만족하고, 시작 시점의 설정 revision·연결 handle·연결 세대가
같으며 `Ready`일 때만 `take_clipboard_text()`로 마지막 텍스트를 전달한다. 실패는 연결 상태를 바꾸지 않고 다시 시도하지 않는다.
끄면 대기 텍스트와 진행 중 결과를 버린다. 이름 끝의 `;`, 제어 문자, 1024 UTF-16 단위 초과 이름은 건너뛴다.

## 명령과 입력

세션·창·pane 선택과 관리 명령은 제출 시 연결 세대를 기록하고 실행 직전에 다시 확인한다.
데스크톱에서 `Connection::session_action`으로 목록을 선택하거나 선택 후 분할할 때는
대상 탭의 상태를 함께 전달해 요청을 받기 전에도 연결 핸들과 세대를 확인한다.

연결별 actor 한 개가 명령을 직렬화한다. 입력 요청 하나의 조각들은 해당 요청 내에서
연속 전송하며 snapshot/관리 명령이 중간에 끼지 않는다. tmux 입력은 최대 256바이트씩
hex 인코딩한다. 같은 대상·revision으로 대기 중인 입력 요청은 최대 16개를 묶고, 조각을
한 번에 최대 16줄씩 써서 응답을 함께 기다린다. 대상·허용 상태는 쓰기마다 다시 검사하며,
실패한 요청의 남은 조각은 보내지 않는다. 같은 쓰기에 이미 실린 조각은 tmux가 실행한다.
psmux는 명령마다 응답을 기다리므로 한 조각씩 전송하고 거절되면 그 요청의 남은 조각을 폐기한다.
목록 갱신(`list-sessions`·`list-windows -a`·`list-panes -a`)과 그 앞의 선택·관리·크기 명령도
줄마다 별도 명령으로 한 번에 써서 한 번 왕복으로 처리한다. Control Mode가 없을 때의 목록은
태그를 붙인 세 목록을 `tmux` 한 번의 exec으로 받는다. 입력 한 요청은 UTF-8 변환 후 1..65,536바이트, 대기 요청은 32개 이하다.
이는 **요청별 64KiB, 32개 대기 슬롯**이며 기존 구현이 64KiB 총 대기 메모리를 보장했다는
의미가 아니다. 실행 중 요청 1개를 포함한 입력 payload 상한은 33×64KiB다.

`submitInput(target, bytes)`는 Accepted(requestId), InvalidArgument, QueueFull,
StaleGeneration, NotReady, Closed 중 하나를 즉시 반환한다. Accepted는 원격 처리 완료가
아니다. 실행 직전 세대를 다시 검사하고 완료 이벤트를 Sent/Cancelled/StaleGeneration/
TransportLost로 전달한다. 완료 결과는 `Completion { request_id, outcome, error }`이며 outcome은
Sent(입력)/Completed/Cancelled/StaleGeneration/TransportLost(Network)/Failed다. 연결 단절 시 전송 성공 범위를 알 수 없는 요청도
TransportLost로 끝내며 **자동 재전송하지 않는다**. 확인·복구 중 입력은 거절한다. 확인 시작 전 대기하던 입력도 취소하며 실패 입력을 재전송하지 않는다.
포커스가 바뀌어도 이미 수락한 입력은 원래 pane으로만 가거나 취소된다. 키·텍스트 입력은 `PaneTarget::same_input_destination`으로
연결 핸들·pane ID·`connection`/`pane` 세대만 비교하므로 크기 세대만 달라진 경우는 목적지 변경으로 취급하지 않는다.
이 검사는 제출 시, 실행 직전, 남은 조각을 쓰기 전마다 반복하며 불일치는 StaleGeneration이다.
`Restoring && resizing`인 동일 대상의 입력은 기존 큐로 받으며, 실제 연결 검사·재접속에는 받지 않는다.
외부 클라이언트가 크기를 바꿔도 입력 대상·보이는 pane 구성·모드가 같고 일시정지된 pane이 없으면 크기 변경으로 처리한다.
좌표가 포함된 마우스 보고는 제출·전송 시 크기 세대까지 검사한다. 별도 입력 보관·재전송 큐는 없다.

취소는 requestId 기준으로 멱등적이다. 이미 보낸 바이트는 회수하지 않는다. 관리 명령의
불확정 원격 결과도 자동 반복하지 않고 refresh로 확인한다. UI의 삭제 확인 후에만
형식화된 삭제 명령을 제출한다.

## 출력·역압력·스냅샷

연결 전체에서 대기+전달 중인 **모든 pane 출력 payload 합이 262,144바이트 이하**다.
개별 전달은 최대 16,384바이트, 메타데이터 이벤트를 포함해 미확인 이벤트 256개 이하다.
구독별 unbounded channel, snapshot을 전부 별도 버퍼로 누적하는 우회는 금지한다.
Android 복구 화면은 원격 출력 버퍼와 별개로 마지막 렌더링 창의 DOM 사본 하나를 유지한다.
새 layout/Reset 전에 보관하고 현재 구독의 모든 pane 표시 완료 뒤 해제한다.
일반 pane 스냅샷의 취소·시간 초과와 복구 실패는 이 화면을 지우지 않는다.
프로토콜 파서의 별도 안전 상한(행 1MiB, 응답 4MiB)은 이 출력 예산과 구분해 계측한다.

수신측은 실제 터미널 엔진이 이벤트를 적용한 뒤 `ack(subscription, sequence)`한다.
전달 직후/FFI 복사 직후 ack하지 않는다. ack는 구독의 연속 sequence까지만 누적 가능하며
미전달 번호는 InvalidArgument, 이미 확인한 번호는 멱등 성공이다. ack된 바이트만 예산을
반환한다. 구독당 소비자 한 개. 느린 소비자는 SSH read까지 역압력을 전달한다.
tmux `pause-after`/pause 후에는 resume 전에 새 snapshot을 얻는다.

패널별 순서는 Resize → ResetBegin → ResetChunk* → ResetEnd → Live*다. 초기 크기를
적용하기 전에 reset/live를 그리지 않는다. snapshot 생성 중 live 출력은 같은 제한 예산에
포함하거나 원격에서 pause하고 snapshot 경계 이후로 재개한다. 누락/중복 여부는 연속
번호 fixture로 검사한다. snapshot 실패 시 부분 화면을 Ready로 발표하지 않는다.

첫 연결·세션 선택 전에 구독한 화면의 snapshot 요청은 attach가 만드는 전체 캡처로 충족한다.
초기 snapshot 바로 뒤나 요청 큐 맨 앞의 resize는 첫 화면에 적용하고 완료 이벤트는 제출 순서대로 반환한다.
이미 연결된 화면에 새로 구독하면 다시 캡처한다. tmux는 최대 4개 pane을 한 명령 목록으로 보내고
각 pane의 결과를 순서대로 처리한다. psmux는 한 pane씩 처리한다. 캡처 도중 pane이 사라지면
목록을 한 번 다시 읽어 남은 화면을 복원한다. 원래 입력·관리 명령은 반복하지 않는다.
제어 응답 제한 시간에는 수신한 출력을 렌더러가 적용하고 ACK하기까지 기다리는 시간을 포함하지 않는다.

resize 후 크기·모드가 달라진 보이는 pane만 다시 캡처하며, 캡처마다 연결 공용 size 카운터를 올려 그 pane의 렌더 target을
교체한다. 외부 split/kill/resize는 서버 레이아웃으로 상태를 갱신하고 영향받는 패널만 복원한다. 구독 해제/패널 삭제/새 세대에서 오래된 출력과
스냅샷 결과를 폐기하고 예산을 반환한다. 이미 UI로 넘어간 옛 버퍼도 세대 확인 후 적용하지
않고 ack/해제한다. 여러 패널 출력은 pane별 순서를 보존하며 tmux 제어 스트림 순서로 전달한다.

## 상태, 종료, Android 수명

상태와 출력 구독은 별개다. 상태 스냅샷은 최신 값으로 합칠 수 있지만 신뢰 요청·명령 결과·
종료 이벤트는 잃으면 안 된다. 명령 결과는 제한된 요청 슬롯과 함께 유지하며 슬롯이 찼으면
새 요청을 거절한다. 종료·취소·연결 확인은 데이터 큐와 별도 제어 경로/취소 토큰을 사용한다.
제어 요청에는 데이터 33슬롯과 별도로 3슬롯을 예약한다. 중복 연결 확인은 같은 request ID로 합친다.
`checkConnection`은 별도 세션을 열지 않고 기존 SSH의 keepalive 응답을 최대 3초 기다린다.
검사는 일반 명령 큐와 독립적으로 실행한다. Local은 SSH 검사 없이 actor에서 tmux/psmux 상태를 확인한다.
성공 결과는 현재 연결 세대를 검사한 뒤 actor에서 목록/대상을 확인하고 변경·일시정지된 패널만 캡처한다.
정상 확인은 화면을 보존하며 새 구독과 실제 재접속에는 전체 snapshot을 유지한다. snapshot 조각은 시작 당시 구독에만 속한다.
네트워크 오류는 첫 재시도 즉시, 이후 각각 1초 간격으로 최대 3회 재접속한다.
인증 응답을 기다리다 전송이 끊기거나 시간이 초과된 경우도 네트워크 오류다. 키 해석 실패, 인증 거절,
추가 인증 요구와 호스트 지문 불일치에는 자동으로 재시도하지 않는다.
수동 재시도는 즉시 새 3회 주기를 시작하며 진행 중 접속을 중복 시작하지 않는다.
복귀 시 소진된 네트워크 실패는 새 예산을 시작하고 사용자 정지·종료와 인증/호스트키 오류는 유지한다.

`close()`는 멱등적이며 출력 ack를 기다리지 않는다. 새 요청을 Closed로 거절하고 출력 구독·버퍼를 즉시 반환한 뒤
actor에 정지를 알린다. actor는 진행 중 입출력·타이머와 SSH/control client를 버리고, 미완료 요청을 Cancelled 결과로 남긴 뒤
상태를 Closed로 바꾸고 연결 세대를 올린다. `join()`은 이 종료를 기다린다. tmux 서버·세션·원격 pane 프로세스에는 종료 명령을 보내지 않는다.
완료 후 subscriptions/buffered bytes가 0이며 이후 출력 polling·구독은 Closed다.
일반 SSH shell 종료는 PTY 종료로 별도 구분한다.

Android 프로세스 런타임이 연결 핸들을, Activity의 WebView가 출력 구독을 소유한다.
화면 재생성은 런타임 연결을 유지하되 WebView 출력 구독을 교체하고 새 snapshot을 요청한다.
task 제거는 구독·명시적 코어 종료·외부 객체의 `close()`까지 수행한다.
native await 취소는 호출 종료와 코어 작업 취소를 구분해 정의한다.
[UniFFI async 취소](https://mozilla.github.io/uniffi-rs/latest/futures.html)와
[Kotlin 명시적 객체 해제](https://mozilla.github.io/uniffi-rs/latest/kotlin/lifetimes.html)를
따르며 GC/finalizer만으로 네이티브 자원 회수를 보장하지 않는다.

## 저장·호환·복귀

`CredentialStore`/`FileStore`는 플랫폼 어댑터다. Android Keystore, Windows DPAPI,
macOS Keychain, Linux Secret Service의 저장 실패를 Storage로 전달하며 평문 fallback은 없다.
Linux는 서비스 부재·잠금을 StorageUnavailable·StorageLocked로 구분한다.
최초 키 신뢰는 사용자 승인 후 보호 저장이 성공해야 다음 연결에 적용한다. 변경된 키는
인증 전에 차단한다. 비밀번호·RSA·Ed25519·암호화 키 실패를 Network로 분류하지 않는다.

설정은 기존 `LocalState` 필드·enum 이름·기본값·ID·credentialRef·trust를 보존한다.
알 수 없는 설정 필드는 기존처럼 읽기에서 무시하지만 호환되지 않는 타입/잘못된 ID는
실패한다. 설정 파일은 최대 16MiB, 쓰기는 임시 파일 후 원자 교체를 우선한다.
바이트 동일성 대신 모델 의미의 왕복 호환성을 검사한다. 데스크톱 창/레이아웃은 별도
`workspace-layout.json`이며 기존 settings에 혼합하지 않는다.

후보 저장 영역은 기존 앱과 분리하며 사용자 데이터 자동 이전은 구현하지 않는다.
Android ID와 Kotlin 패키지 루트는 `kim.jujin.dglc`이며 초기 앱과 별도로 설치된다.
기존 Keystore 키 별칭·Keychain 서비스·DPAPI entropy는 저장된 자격 증명 호환성을 위해 보존한다.
Kotlin 패키지 변경은 저장 키 교체나 초기 앱 데이터 자동 이전을 수행하지 않는다.

## 구현 매핑

- `dgl_core::connection::Connection`이 actor를 소유한다. SSH는 `Connection::start`, 데스크톱 Local은 `Connection::start_local`로 만든다. `input`/`action`은 request ID,
  `state()`는 sequence 포함 최신 스냅샷을 공유 `Arc`로 반환해 조회가 복제를 만들지 않고, 갱신은 읽는 쪽이
  스냅샷을 보유할 때만 복사한다. `sequence()`는 변경 확인만 한다. `completions()`는 한 번만 소비하는 제한된 결과를 반환한다.
  `close()` 후 `join()`과 완료 결과 조회는 허용되며, 일반 요청은 Closed다.
- `NativeConnection`은 상태/명령/대상을 JSON으로 전달하고 출력은 바이트 record와 `NativeOutputKind` enum으로 전달한다.
  상태 JSON의 `derived`는 코어가 계산한 관측 여부(`observing_agents`)와 재시도 판정(`reconnecting`, `retry_available`, 소진, 지역화 문구)이다.
  `network_notice`는 즉시 재시도에도 실패했을 때 별도 경고를 표시한다. 진행 상태와 개별 입력 완료는 지연시키지 않는다.
  어댑터는 이를 다시 계산하지 않고 플랫폼 고유의 출력·표시 상태만 더한다. 데스크톱 재시도 패널은 확인 중 숨기는
  `offers_retry()`를 쓰며, 코어는 확인 중에도 재시도 요청을 받아 진행 중인 확인과 합친다.
  원시 tmux/shell 문자열은 UI에 노출하지 않는다. Kotlin은 `stop → jobs join → shutdown → close`로 해제한다.
  콜백 대신 상태·결과·출력을 각각 polling하며 결과는 요청 슬롯과 함께 보존한다. 상태는 `state_sequence()`가
  바뀔 때만 `state_json()`을 받아 파싱하고, 같은 스냅샷의 원격 목록·에이전트 디코드는 반복하지 않는다.
- 연결당 출력 구독 하나로 현재 창의 모든 보이는 pane을 전달한다. 구독 교체는 이전 출력 예산을 반환하고 오래된 구독을 거절한다.
- GPUI는 alacritty 엔진 적용 후, Android는 xterm write callback 후 ack한다. Kotlin은
  적용 직전에 `acceptsOutput(targetJson)`으로 다시 확인하고, 거절한 이벤트도 ack한다. 구독이 없으면 화면 출력 큐를 만들지 않는다.
- 데스크톱 보안 저장은 `desktop/src/storage.rs`가 macOS Keychain(`storage/macos.rs`)·Windows DPAPI(`storage/windows.rs`)·
  Linux Secret Service(`storage/linux.rs`)를 선택한다. Android는 `app/src/androidMain`의 `AndroidCredentialStore`(Keystore)를 후보 전용 디렉터리
  (`noBackupFilesDir/rust-candidate-v1`, `androidApp`의 `EngineFactory.kt`)에 사용한다. 플랫폼 자격 증명을 코어 생성 시 전달하고 코어에 OS UI를 넣지 않는다.
- `:mobileUi`는 Rust 연결 어댑터를 소유하며 Compose/xterm 화면·플랫폼 렌더러는 `:app`의
  재사용 컴포넌트를 호출한다. 앱 엔진 선택은 없으며 이전 엔진은 테스트 소스에서만 컴파일한다.
- 키 생성·공개키 추출은 UniFFI `generate_key`/`public_key`를 통해 Rust에서 수행한다.
  Kotlin `KeyTools`는 UI 경계이며 SSHJ/BC 런타임 의존성은 없다.
- 데스크톱 그룹 배치는 `workspace-layout.json`, 기기별 호스트 ID 순서는 `host-order.json`, 창모드 크기는 `window.json`,
  Local 최근 대상은 `local-session.json`에 저장한다. 공통 설정·동기화 형식과 공개 API는 유지한다. 탭·연결·자격 증명은 배치 파일에 저장하지 않으며 재실행 시 그룹을 빈 상태로 만든다.

공통 fixture·출력 큐/종료·인증·복구 검사와 미검증 항목은
[검증 기록](VALIDATION.md)을 따른다. 자동 검사는 실제 IME/모든 VT 상태의 증거가 아니다.

## 탐색·포커스

- `Action::SelectTarget { session, window?, pane? }` / JSON `selectTarget`는 세션 ID와 선택적인 창·패널 ID를 받는다. 세션 선택 화면에서 목록에 있는 세션 ID만 지정하면 바로 연결해 현재 목록과 화면을 읽는다. 창·패널을 지정하면 최신 목록에서 소속을 확인한 뒤 대상 선택과 snapshot을 한 요청으로 순차 실행한다. 생략된 대상은 해당 세션/창의 활성 패널을 우선한다. 기존 `selectSession`·`selectPane`는 유지한다.
- 저장된 세션 ID는 연결을 먼저 시도하고 사라졌으면 목록을 다시 읽는다. tmux는 `-N`으로 빈 서버의 자동 시작을 막는다.
- 연결 전 초기 목록도 세션·창·패널을 모두 제공한다. 빈 세션 목록이면 하위 조회를 생략한다.
- `Operation::FocusPane { target, direction }` / JSON `focusPane`는 `%N`과 `L/R/U/D`만 허용한다. `select-pane -t '%N' -L/-R/-U/-D` 실행 뒤 창의 실제 활성 패널을 다시 조회하고 입력 PaneTarget(포커스 세대)·화면을 함께 갱신한다. 현재 표시 패널과 다른 시작 target은 StaleGeneration으로 거부한다.
- 같은 세션의 외부 창·활성 pane 선택을 반영한다. 다른 세션으로의 이동은 따라가지 않는다. 출력 target은 pane별 렌더링 식별자, 입력 target은 현재 포커스를 사용한다.
- 데스크톱 resize는 터미널별 한 요청만 진행하며 이후 크기는 최신 값으로 병합한다. 요청 완료 후 달라진 최신 크기를 보낸다.
- SSH 연결마다 한 번, 연결을 막지 않고 이전 연결이 남긴 control client를 SIGTERM으로 정리한다. tmux는 보낼 출력이 밀린 채 끊긴
  control client를 끝내지 않기 때문이다. 같은 사용자·같은 tmux 경로·DGL의 attach 인자·부모 PID 1·1분 이상·`list-clients`에 없음을
  모두 만족할 때만 대상이며, 하나라도 읽지 못하면 보내지 않는다. 세션·pane·원격 작업은 바꾸지 않는다.
  tmux 3.3a는 끝나지 못한 client도 목록에 남겨 정리하지 않는다. Windows psmux와 Local 연결은 대상이 아니다.
- `Action::ClaimSize { force }` / JSON `claimSize`(`force` 기본 false)는 대상 없는 `select-window`로 이 control client를 현재 창의
  최근 클라이언트로 만들어 tmux 기본 `window-size latest`에서 창이 이 클라이언트의 요청 크기를 따르게 한다. 선택 창·pane은 바꾸지 않는다.
  `select-window`의 크기 변경은 지연 적용되므로 같은 왕복에 `refresh-client -C`를 보내 즉시 적용·캡처한다. 크기가 다른 창을 DGL이 선택할 때도 같다.
  Ready/Restoring이 아니면 즉시 `NotReady`다. resize처럼 크기만 바뀐 재캡처 중에도 같은 대상의 키 입력을 받으며,
  claim 뒤에 대기하던 좌표 입력은 크기 세대가 바뀌어 StaleGeneration이다.
  자동 재접속의 attach는 `-f ignore-size`로 크기를 세지 않고 첫 claim이 `refresh-client -f '!ignore-size'`로 되돌린다.
  창을 가져간 클라이언트가 없으면(목록 크기가 요청 크기와 같으면) 다음 resize도 되돌린다.
  첫 연결과 `selectSession`·세션 전환 attach는 크기를 가져온다.
  `State.displaced`는 목록에서 현재 창 크기가 요청 클라이언트 크기와 같다가 달라지면 true, 다시 같아지거나 claim·분리·재접속하면 false다.
  `force: false`는 displaced일 때만 실행하므로 다른 window-size 정책에서 효과 없는 claim은 다음 이탈 전까지 반복하지 않는다.
  플랫폼은 창 활성화·연결 전환 때 force로(연결 중 거절은 Ready에서 한 번), 자동 응답이 아닌 사용자 입력 직전에는 displaced일 때만 보내며 결과·오류를 표시하지 않는다.

## 창 단위 렌더링

`State.window`와 `render_targets: pane ID → PaneTarget`을 추가했다. 출력 target은 입력용
`Connection.target()`과 독립적이다. 포커스 변경은 렌더러 세대를 무효화하지 않는다.
`RemoteWindow`에 width/height/zoomed/visible_layout, `RemotePane`에 left/top을 추가했다.
`ResizePaneTo`는 검증된 pane에 셀 단위 width/height를 요청한다. 코어 `State::accepts_output`을 UniFFI `accepts_output`으로
노출해 Android가 현재 렌더링 대상을 확인한다. bridge 입력은 원래 pane과 입력 target을 함께 제출한다.
기존 저장 키·입력 ACK·출력 예산·Windows 빌드 진입점은 유지한다.
자세한 계약은 [TMUX_WINDOW_SYNC.md](TMUX_WINDOW_SYNC.md)를 따른다.

Android Kotlin의 `ConnectionStatus.presenting`은 탭 재부착·창 전환의 최신 화면 준비 상태이며 기본값은 false다.
true이면 `acceptsInput`/`acceptsPointer`를 차단한다. `TerminalSurface.presentationPending(active, preview)`는
측정·렌더링을 유지하면서 불투명 로딩 표시를 제어한다. `presentingPreview`/`preview`는 마지막으로 공개한 같은 창에 재부착하는 경우로,
불투명 표시 대신 고정한 이전 화면을 유지하고 공개 확정 뒤 `releasePresentationCache()`로 푼다. 현재 구독·연결·창 전환 세대의 모든 보이는 pane이
`ResetEnd` 렌더 ACK를 보내고 snapshot 요청과 코어 복원이 끝나면 공개한다. Rust·UniFFI wire 형식은 바꾸지 않는다.

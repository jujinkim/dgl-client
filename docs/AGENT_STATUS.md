# Claude Code·Codex·AGY·Grok Build 관측·상태·알림

Mac·Windows·Linux·Android는 같은 Rust 관측 모델과 알림 큐를 사용한다.
이벤트(활동·질문·승인·응답·오류)와 별도로 계정·남은 사용량·컨텍스트·프롬프트 캐시·모델·추론 수준을 요약한 [에이전트 상태 HUD](#에이전트-상태-hud)를 제공한다.
관측은 데스크톱 Local과 SSH 양쪽에서 접속 대상의 모든 세션을 조회한다. macOS·Linux에서는 tmux, Windows OpenSSH와 Windows Local에서는 psmux를 사용한다. 일반 SSH 셸은 pane 관측 정보가 없다.

현재 상태와 알림 기록은 독립적이다. 현재 pane에서 상태를 확인하면 입력 대기, 작업 중, 명령 실행 중, 승인·답변 대기 등을 표시한다. 프로세스 이름만 식별되면 상태 표시를 숨긴다.

| CLI | 기본 읽기 전용 관측 | 선택 연동으로 추가되는 정보 |
|---|---|---|
| Claude Code | `claude agents --json`에서 pane의 PID에 해당하는 상태와 대기 사유 | 도구 실행·질문·승인 훅, 상세 모듈의 컨텍스트·한도 |
| Codex | 실행 중인 app-server의 `thread/loaded/list`, `thread/read`로 귀속된 TUI의 작업·입력·승인 대기 확인 | 명령 전후 훅, 컨텍스트 토큰, 선택한 경우 계정 한도 |
| AGY | pane의 CLI 프로세스 | 도구·질문·승인 훅과 statusline의 `agent_state`, 컨텍스트·quota |
| Grok Build | pane의 CLI 프로세스 | 도구·질문·승인 훅, 세션 컨텍스트와 선택적 ACP 크레딧 한도 |

AGY가 보고하는 도구 확인 대화상자는 승인 대기로, Grok의 터미널 도구 호출은 명령 실행으로 표시한다. [AGY statusline](https://antigravity.google/docs/cli/statusline) · [Grok 훅 입력 규격](https://github.com/xai-org/grok-build/blob/main/crates/codegen/xai-grok-pager/docs/custom-hooks.md)

상태 조회는 터미널에 명령을 입력하지 않는다. Codex 제어 소켓이나 Claude의 상태 명령이 없는 버전에서는 설치된 훅이 보내는 상태를 사용한다.

## 에이전트의 결과 링크

[터미널 미리보기](USAGE.md#터미널-링크와-파일-미리보기)는 CLI의 프로세스 이름이나 대화 기록을 조회하지 않는다. 화면 셀에 붙은 OSC 8 주소와 선택한 텍스트를 사용한다. 다음은 구현을 검토한 출력 형식이며, 각 CLI 버전과 기기 조합의 실기 호환성 목록은 아니다.

| 도구 | 확인한 출력 방식 |
|---|---|
| [Codex CLI](https://github.com/openai/codex/blob/rust-v0.179.0/codex-rs/tui/src/terminal_hyperlinks.rs#L289-L296) | 웹 주소와 검증된 로컬 파일에 링크 정보를 붙인다. Codex 내부 문서나 에이전트로 연결되는 문구에는 터미널용 주소가 없을 수 있다. [이미지 직접 표시](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/tui/src/transcript_image.rs)는 터미널 그래픽 기능에 따라 달라진다. |
| [Claude Code](https://github.com/anthropics/claude-code/blob/main/CHANGELOG.md) | 지원 터미널의 파일 경로와 웹 링크에 OSC 8을 사용한다. Markdown 링크가 문구와 괄호 안 주소로 표시되기도 한다. |
| [Antigravity CLI](https://antigravity.google/docs/changelog/?tab=cli) | 터미널에 따라 OSC 8을 사용한다. [자체 결과 뷰어](https://antigravity.google/docs/cli/artifacts/)에만 있는 파일은 경로가 필요하다. |
| [Grok Build](https://github.com/xai-org/grok-build/blob/main/crates/codegen/xai-grok-markdown/src/output.rs) | Markdown 링크의 대상과 줄별 셀 범위를 구분해 관리한다. |
| [OpenTUI](https://github.com/anomalyco/opentui/pull/607), [Pi](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/terminal-setup.md) | Markdown 하이퍼링크와 터미널 기능 감지 여부에 따라 주소 전달이 달라진다. |

Gemini CLI, OpenCode 등 다른 도구도 같은 형식으로 출력하면 동일한 조작을 사용할 수 있다. tmux나 CLI 설정은 변경하지 않는다. Kitty Graphics, Sixel, iTerm2 인라인 이미지 스트림은 해석하지 않는다. 대화 파일을 읽거나 이미지 미리보기를 위해 외부 서버에 파일을 업로드하지 않는다.

## CLI 실행 메뉴

하단 `…` 메뉴가 기본 설정에서 활성 터미널에 보내는 명령입니다. 명령 뒤에 Enter를 한 번 전송합니다.
CLI 설치·로그인은 원격 환경에서 준비하며 DGL은 기존 프로세스를 종료하거나 다시 로그인하지 않습니다.

| 서비스 | Bypass 꺼짐 | Bypass 켜짐 |
|---|---|---|
| Claude Code | `claude` | `claude --dangerously-skip-permissions` |
| Codex | `codex` | `codex --yolo` |
| AGY | `agy` | `agy --dangerously-skip-permissions` |
| Grok Build | `grok` | `grok --always-approve` |

입력 불가 상태에서는 실행하지 않습니다. 메뉴를 연 뒤 연결·탭·pane이 바뀌면 닫으며 실패한 입력을 재전송하지 않습니다.
입력 대상 pane 아래에서 네 CLI 중 하나의 프로세스가 최근 10초 안의 관측으로 확인되면 실행 항목을 비활성화하고 메뉴 위에 실행 중인 CLI를 안내합니다.
명령이 그 CLI의 프롬프트로 제출되는 것을 막기 위한 것이며, 표시할 때와 누를 때 모두 확인합니다. 같은 세션의 다른 pane에서 실행 중인 CLI는 막지 않습니다.
관측이 오래됐거나 없는 경우(일반 SSH 셸 포함)는 상태를 알 수 없으므로 막지 않습니다. 관측은 약 2초 간격이라 CLI를 직접 시작한 직후에는 감지되지 않을 수 있습니다.
서비스명을 누르면 체크한 옵션으로 실행합니다. 서비스명 바로 오른쪽의 **Bypass** 체크박스는 기본으로 꺼져 있습니다. **설정 → CLI 바로 실행**에서 서비스별 Bypass 매개변수와 옵션의 이름·설명·종류·값을 편집합니다. 환경변수는 `NAME=value`로 입력하고, 매개변수는 셸에서 사용할 공백과 따옴표를 그대로 입력합니다. 선택한 환경변수, 실행 파일, Bypass 매개변수(체크한 경우), 선택한 매개변수 순서로 조합합니다. Windows psmux에서는 기본 PowerShell에 맞춰 실행 뒤 환경변수를 복원합니다.

체크박스를 누르면 메뉴가 열린 채 이 기기에 서비스별 선택 상태를 저장합니다. Bypass 매개변수와 옵션 정의는 [파일 동기화](CLOUD_SYNC.md#데이터-범위)로 공유되지만 체크 상태는 기기마다 유지합니다. 각 체크박스 위에는 작은 이름 라벨이 표시됩니다. 좁은 창에서도 서비스명과 Bypass는 고정되며, 오른쪽의 추가 옵션은 등록 순서대로 가로로 스크롤할 수 있습니다. 전체 이름과 설명은 데스크톱에서 마우스를 올리거나 Android에서 길게 눌러 확인합니다.

Claude Code의 기본 옵션 **Code Mode**는 처음에 꺼져 있습니다. Bypass가 꺼진 상태에서 Code Mode를 체크하고 서비스명을 누르면 POSIX 셸에 `CLAUDE_CODE_EXPERIMENTAL_CODE_MODE=1 claude`를 보냅니다. 첫 사용 확인은 Claude Code가 터미널에 표시합니다. 설정에서 삭제한 옵션은 다음 실행에도 삭제된 상태를 유지합니다. [Claude Code 공식 문서](https://code.claude.com/docs/en/code-mode#try-code-mode)

Git 저장소에서 **Worktree**를 체크한 뒤 서비스명을 누르면 새 Git 워크트리에서 세션을 시작합니다. Claude Code, Codex, Grok Build가 지원하며 각각 `claude --worktree`, `codex --worktree`, `grok --worktree`로 실행합니다. 기본값은 꺼짐입니다. [Claude Code CLI](https://code.claude.com/docs/en/cli-reference) · [Codex CLI](https://developers.openai.com/codex/cli/reference/) · [Grok Build 워크트리](https://docs.grok.com/build/features/worktrees)

실행 메뉴에는 AGY·Grok Build 배지를 표시하지 않습니다. 두 CLI의 에이전트 관측은 실험 지원입니다. 실제 CLI별 확인 범위는 [검증 이력](HISTORY.md#에이전트-훅과-상태-관측)에 있습니다.

## 사용 방법

1. 호스트에 연결한 뒤 호스트 메뉴의 **에이전트 상태**를 열면 기본 상태를 볼 수 있다. 창 행 오른쪽 상태 버튼은 그 창의 모든 pane 관측 상세를 연다. 기본 조회는 연결 중에 Python 관측기를 실행하며 서버에 DGL 도우미나 훅을 설치하지 않는다.
2. **에이전트 연결**을 열면 에이전트별 버전과 훅 설치 상태를 확인할 수 있다. 수동 모드와 바이브는 같은 호스트 계정의 훅과 상세 수집 설정을 공유한다. 한 번 설치하면 같은 계정의 다른 세션과 프로젝트에도 적용된다.
3. 원하는 에이전트의 **훅 설치**를 누르고 설정 파일 경로를 확인한다. **훅 목록**을 펼치면 추가할 이벤트가 보인다. [상세 상태 수집](#상세-상태-수집-선택)은 처음에는 꺼져 있다. 필요한 경우에만 선택한다. 다른 에이전트에도 함께 적용하려면 해당 이름을 체크한다. **훅 설정 적용**을 누르면 선택한 에이전트의 설정만 바뀐다.
   Codex **0.163.0 이상**, Claude Code **2.1.310 이상**의 정식 릴리스에서 설치할 수 있다(실제 수신 검증은 0.163.0·2.1.310, 아래 표). 그보다 낮은 버전, pre-release·비정상 버전 문자열은 설치에서 제외한다. AGY·Grok Build는 설치된 CLI에 실험 지원으로 설치를 허용한다. 미설치·설정 오류는 CLI별로 표시하며 다른 정상 CLI의 설치를 막지 않는다.
4. Codex에서는 `/hooks`에서 추가된 도우미 명령을 직접 검토·신뢰한다. 앱은 훅 신뢰를 우회하거나 CLI를 재시작하지 않는다.
5. **훅 설치됨**과 **훅 및 상세 수집 설정됨**은 설정 파일 기준이다. 에이전트를 새로 실행한 뒤 **에이전트 상태**의 **수신 확인 이벤트**에서 실제로 받은 이벤트를 확인한다. 데스크톱에서는 관측 항목에 마우스를 올리면 수신한 이벤트와 진단 ID를 볼 수 있다. 새 실행 또는 다음 실제 훅 수신 전에는 기존 실행의 상태를 복원하지 않는다.
6. **설정 → 에이전트 → 에이전트 알림**에서 종류별 알림과 **OS 알림**을 설정한다. 종류별 알림은 기본 켜짐, OS 알림은 기본 꺼짐이다.
   같은 화면의 **에이전트 상태**·**표시 항목** 그룹에서 HUD 표시 위치와 항목을 고른다.

해제하려면 해당 에이전트의 **관리 → 훅 제거**에서 대상과 경로를 확인하고 **훅 제거**를 누른다. 선택한 에이전트의 DGL 훅과 상세 수집만 해제하고 기존 사용자 훅은 보존한다. 도우미·관측 DB와 설정 백업은 호스트에 남는다.
해제 시 해당 CLI의 최신 관측을 비우고 DB 세대를 바꿔 이전 이벤트의 재알림을 막는다.
설정 변경 충돌 또는 비정상 설정은 덮어쓰지 않고 재검사를 요구한다. 여러 설정 파일을 바꾸는 도중
실패했다면 일부 파일이 적용되었을 수 있으므로 다시 검사한다. 파일별 백업과 원자적 교체를 사용하며,
다른 프로그램이 같은 파일을 교체 직전에 쓰는 극소한 경쟁 조건까지 POSIX 파일 API로 완전히 잠그지는 못한다.

## 표시가 뜻하는 것

| 표시 | 의미 |
|---|---|
| 서비스 아이콘 | 최근 조회에서 상태·수집 항목·이벤트를 확인한 CLI를 표시. 현재 단계가 확인되면 상태 아이콘을 함께 표시 |
| ↻ 활동 | 요청·도구 등 작업 이벤트가 관측됨 |
| ? 질문 / ◇ 승인 | 배지에서는 현재 답변·승인 대기, 알림에서는 요청이 발생한 시점 |
| ○ 입력 대기 | 배지에서는 현재 입력 대기, 알림에서는 Stop 수신 시점 |
| ! 오류 | 공식 오류 훅을 받았음. 종료 코드나 화면 문구로 추정하지 않음 |

창의 대표 상태는 액션 대기, 오류, 명령 실행, 작업 중, 입력 대기 순으로 고른다. 상세에 표시하는 마지막 이벤트는 별도로 보관한다. 읽지 않은 이벤트와 관측은 별개다.
다른 작업이 진행되어도 읽지 않은 질문은 알림에 남는다. 읽음 처리나 알림 클릭은 원격 입력·승인을 전송하지 않는다.
서브에이전트 이벤트는 별도 실행 주체로 표시하며 `SubagentStop`을 부모의 Stop으로 올리지 않는다.
같은 CLI 프로세스의 다른 대화도 별도 주체로 구분한다. AGY는 새 실행의 `SessionStart`로 주 대화를 연결하므로 이미 실행 중인 CLI에 설치한 것만으로 상태를 복원하지 않는다.
사이드바 창 버튼은 테두리 없이 서비스 아이콘 → 상태 아이콘 → 읽지 않은 수 순으로 표시한다. 창 버튼은 합쳐진 세션 행에도 표시한다. 상태·읽지 않은 이벤트 수·상세의 실행 목록은 같은 연결과 창으로 필터링한다. 최근 10초 안에 유효한 조회가 없거나 표시할 정보가 없으면 창 버튼을 숨긴다. 연결 탭 집계 배지는 표시하지 않는다.
Android의 tmux 세션 목록도 같은 표시를 사용한다. 데스크톱에서는 새 탭의 첫 관측을 기다리는 동안 같은 호스트를 조회하던 연결의 최신 목록을 표시한다. 선택한 세션이 사라져도 SSH 연결이 살아 있으면 다른 세션의 에이전트를 계속 관측한다.
배지 상세와 알림에서 세션·창·패널로 이동할 수 있다. 종료·재생성된 대상은 이동을 거부하고 재접속하지 않는다.

## 서비스별 수집 계약

아래는 공식 계약에 맞춰 **수집 가능한 이벤트**이다. 설치 검사의 `capabilities`와 훅 목록 `events`는 실제 수신 증거가 아니다. 관측의 `supported`는 해당 실행 주체가 실제 받은 종류만 포함한다.

| 서비스 | 활동 | 질문·승인 | 오류 | 응답 종료·중단 |
|---|---|---|---|---|
| Claude Code | 세션 시작·요청·도구 전후 | `AskUserQuestion`, `PermissionRequest` | `PostToolUseFailure`, `StopFailure` | `Stop`은 응답, `SessionEnd`·`SubagentStop`은 종료 |
| Codex | 세션 시작·요청·도구 전후 | `PermissionRequest`만 지원; 질문 미지원 | 일반 오류 미지원 | `Stop`은 응답, `Interrupt`·`SessionEnd`·`SubagentStop`은 종료 |
| AGY (`test`) | 세션 시작·모델 호출 전후·도구 전후 | `ask_question`, 명시적 `ask_permission` | `PostToolUse.error`, `Stop.error` 또는 오류 종료 사유 | `Stop.terminationReason=model_stop`만 응답; 다른 사유는 종료 |
| Grok Build (`test`) | 세션 시작·요청·도구 전후·권한 거절 | `ask_user_question`, `Notification.permission_prompt` | `PostToolUseFailure`, `StopFailure` | 정상 `Stop`만 응답; `StopCancelled`·`SessionEnd`·`SubagentStop`은 종료 |

AGY의 일반 권한 팝업 감지는 지원하지 않는다. Grok의 `idle_prompt`는 오류·중단 뒤에도 발생하므로 무시하고, `task_complete`도 Stop과 중복 알림을 만들지 않는다.
Grok의 `subagentType`·대화 ID와 AGY의 `conversationId`를 분리하며, 다른 CLI 안에서 실행된 호환 훅을 가까운 CLI 프로세스와 대조해 거부한다. AGY App·IDE의 공유 훅은 CLI 경로와 맞지 않으면 수집하지 않는다. 대화 경로는 확인에만 사용하고 파일을 읽거나 경로·본문을 저장하지 않는다.

관측 도우미는 CLI별 설정·이벤트 어댑터를 사용한다. 출력은 기본 `{}`이며 AGY PreToolUse의 `allow`는 다음 훅/기본 정책에 판단을 맡긴다 (`auto_approve`가 아님). AGY Stop의 빈 decision은 원래 종료를 변경하지 않는다. 승인·거절·계속 실행을 요청하는 출력을 만들지 않는다.

## 에이전트 상태 HUD

실행 중인 AI CLI의 계정·남은 사용량·컨텍스트·프롬프트 캐시·모델·추론 수준을 요약한다. 각 CLI 자체 statusline과는 별개이며 원격 호스트의 관측 도우미가 모은 값을 기존 poll(약 2초)로 읽는다.

| 위치 | 내용 |
|---|---|
| 데스크톱 하단 상태바 | 현재 pane의 포그라운드 AI CLI와 단계를 표시한다. 폭이 840px 이상이면 설정에서 켠 컨텍스트 사용률과 가장 많이 소진한 한도의 잔여율도 표시한다. 누르면 해당 CLI의 상세가 열린다 |
| 데스크톱 우측 사이드바(기본) | 접을 수 있는 전용 사이드바에 같은 CLI 하나의 상세를 표시한다. 탭이나 pane을 바꾸면 선택한 대상에 맞춰 갱신한다. 탭이 하나라도 열려 있으면 CLI가 없어도 안내 문구와 함께 폭을 유지해, CLI 시작·종료나 탭 전환으로 터미널과 tmux 창 크기가 바뀌지 않게 한다 |
| 데스크톱 왼쪽 사이드바 하단 | **우측 사이드바에 표시**를 끄거나 창이 좁을 때 호스트 목록 아래 패널에 같은 내용을 표시한다. 셸로 돌아가면 숨긴다 |
| Android 넓은 화면(840dp 이상) | 상태 행의 단계·컨텍스트·잔여율과 사이드바 하단 패널(데스크톱과 같은 내용) |
| Android 폰 | 현재 pane의 포그라운드 AI CLI에 확인된 단계나 수집 항목이 있으면 헤더 둘째 줄에 표시한다. 누르면 해당 CLI의 상세를 바텀시트로 연다. 호스트 목록 하단에서도 같은 상세를 볼 수 있다 |
| 설정 → **에이전트** → 에이전트 상태·표시 항목 | 상태바 표시·사이드바 표시·우측 사이드바에 표시(데스크톱, 기본 켜짐)와 항목(계정·남은 사용량·컨텍스트·컨텍스트 구성·프롬프트 캐시·모델·추론 수준·예상 비용) 선택. 예상 비용만 기본 꺼짐. 기기 로컬 설정(`Preferences.agentStatus`)이며 설정 동기화·내보내기 대상이 아니다 |

상태바와 왼쪽 패널은 확인된 단계나 수집 항목이 있을 때 표시한다. 우측 사이드바는 펼친 상태 기준으로 작업 공간에 480px(나란히 분할한 그룹의 최소 폭 합이 더 크면 그 값)를 남길 수 있을 때 표시한다. 그룹이 하나면 창 폭 1024px부터다. 상세(팝오버·패널·바텀시트)에는 켜진 항목 중 값이 있는 항목만 표시한다.
호스트 목록 아래에 패널을 표시할 때 데스크톱과 Android에서 손잡이를 드래그하면 에이전트 상태 패널의 높이가 바뀐다. 처음에는 내용에 맞춰 표시하고, 조절한 높이 비율은 이 기기의 탭들이 공유한다.

- 계정 종류(구독·API 키·클라우드 공급자·기업·기타)와 플랜.
- 한도별 사용 % 게이지와 초기화까지 남은 시간. 남은 시간은 `resets_at`으로 앱이 계산한다.
- 컨텍스트 사용 토큰/창 크기 게이지, 자동 압축 기준 %, 컨텍스트 구성 누적 막대와 범례(구성 창 크기 대비 %).
- 프롬프트 캐시의 미캐시 입력·캐시 읽기·캐시 쓰기·출력 토큰, 적중률, 마지막 요청 경과 시간, Claude TTL과 추정 만료.
- 모델·추론 수준·사고 모드, 예상 비용(켰을 때), 관측 시각.

현재 포그라운드 CLI의 마지막 표본이 1시간 이상 전이면 해당 값에 **관측이 오래됨**을 표시한다. POSIX에서는 pane의 터미널 포그라운드 프로세스 그룹, Windows에서는 psmux의 현재 명령과 CLI 프로세스를 대조한다. 하나의 실행을 특정할 수 없으면 상태 패널을 숨긴다.
경과 시간과 초기화·추정 만료까지 남은 시간은 앱에서 현재 시각으로 계산한다. 같은 표본을 보여주는 동안에도 초 단위 표시는 바뀔 수 있다.
컨텍스트 구성은 컨텍스트 항목을 꺼도 따로 표시한다.
사용량 한도는 계정 단위라 같은 계정의 여러 pane이 같은 값을 공유한다. 앱은 계정 키가 같은 관측 중 한도 표본 시각(`limits_at`, 없으면 `at`)이 가장 최근인 한도를 쓴다. 다른 훅이 관측 시각만 갱신해도 오래된 한도가 이기지 않는다.
계정 키는 조직 ID(있을 때) 또는 CLI·계정 종류·플랜의 SHA-256이며 표본 선택에만 쓴다.

### CLI별 제공 항목

| 항목 | Claude Code | Codex | AGY (실험) | Grok Build (실험) |
|---|---|---|---|---|
| 수집 경로 | 훅 + 상세 수집 mod | 훅 + 읽기 전용 캐시 파일·state DB | 훅 + 상세 수집 statusline 래퍼 | 훅 수신 때 세션 파일 읽기 |
| 계정 종류·플랜 | mod `$.session.identity()`. 거부되거나 계정 종류를 모르면 한도 정보가 있을 때만 구독으로 추정 | 수집 안 함 | statusline `plan_tier`(플랜만, 구독/API 키 구분 없음) | 수집 안 함 |
| 남은 사용량 | mod `rateLimits`: 5시간·7일·지출 한도. API 키 계정은 한도 없음 | 선택 시 app-server 계정 한도 | statusline `quota` 버킷: 남은 비율 → 사용 %, 라벨은 버킷 ID | 선택 시 ACP 크레딧 사용률·초기화 시각 |
| 컨텍스트 | mod 토큰·창 크기·% | `PostModelRequest` `total_tokens` + `models_cache.json` 창 크기 | statusline `context_window` | `signals.json` |
| 컨텍스트 구성 | mod `$.session.usage({breakdown: 'summary'})`(로컬 추정, 네트워크 없음) | 제공 안 함 | 제공 안 함 | 제공 안 함 |
| 프롬프트 캐시 | mod 마지막 요청 토큰 + TTL(5m/1h) | `PostModelRequest`(`sampling` 요청만) | statusline `current_usage` | `usage.json` 마지막 turn |
| 모델 | mod, `PostModelSwitch` 훅 | 훅 공통 `model` | 훅 `modelName`, statusline `model` | `signals.json` `primaryModelId` |
| 추론 수준·사고 모드 | 도구 훅 `effort.level` | state DB `reasoning_effort` | statusline `model.effort`, `thinking` | 제공 안 함 |
| 예상 비용 | mod `cost` | 제공 안 함 | statusline `cost.total_usd` | `usage.json` `costUsdTicks` |
| 경보(한도·결제·인증) | `StopFailure.error` | 제공 안 함 | 제공 안 함 | `StopFailure`의 `errorType` 또는 `error` |

- **Claude Code**(2.1.310 이상): mod는 Claude Code 프로세스 안에서 실행되는 플러그인 훅 모듈이다. `session.measure`·`turn.complete`·`session.end`만 구독한다.
  1초에 최대 한 번 `~/.local/share/dgl-agent/v1/claude/<CLAUDE_PID>.json`에 화이트리스트 값만 쓰고, 모든 단계를 예외 처리해 세션을 방해하지 않는다. 세션 ID는 SHA-256으로만 남긴다.
  컨텍스트 게이지의 분자는 마지막 API 응답의 입력 토큰 수이고, 분모는 Claude가 현재 세션에 적용한 자동 압축 창이다. 같은 1M 모델에서 80k를 사용해도 창이 400k면 20%, 1M이면 8%로 표시한다. 자동 압축을 끄면 모델의 전체 창을 사용하고, 세션 창을 확인할 수 없으면 사용 토큰 수만 표시한다. 압축이 실제로 시작되는 기준은 별도로 표시한다. Claude에서 `/autocompact`로 현재 창을 확인할 수 있다. [Claude Code의 자동 압축 창](https://code.claude.com/docs/en/model-config#set-the-auto-compact-window)
  도우미 poll은 관측된 Claude 프로세스 PID로 파일을 찾는다. PID는 앱으로 보내지 않는다. 6시간보다 오래된 파일, 심볼릭 링크, 불완전한 JSON, PID 불일치, 프로세스 시작 전 표본은 무시하고, 24시간 지난 파일은 Claude `SessionStart` 훅 때 정리한다.
  구성 행은 범주·이름·토큰·종류만 남기고 메모리 파일 경로·MCP 도구·에이전트 목록은 버린다. `claude auth status`는 호출하지 않는다.
  상세 수집 없이도 훅으로 모델(`PostModelSwitch`)·추론 수준·경보는 수집한다.
- **Codex**(0.163.0 이상): 설치된 버전이 **0.171.0 이상**일 때만 `PostModelRequest` 훅을 추가한다. 이후 업데이트했다면 연동을 다시 설치하고 `/hooks`에서 추가된 훅을 검토·신뢰한다.
  0.171.0부터 Codex는 같은 `CODEX_HOME`의 모든 TUI를 `codex app-server` 데몬 하나로 처리하고 훅도 데몬이 실행한다. 데몬 환경의 `TMUX_PANE`은 데몬을 처음 띄운 pane이므로 귀속에 쓰지 않는다.
  TUI 공용 데몬(`--managed-daemon`)이 실행한 훅만 귀속하며, IDE 등 다른 클라이언트의 `app-server` 훅은 버린다. 스레드(`session_id`, SHA-256만 저장)는 처음 귀속된 TUI에 고정하고,
  Codex는 스레드와 클라이언트 연결의 대응을 외부에 공개하지 않으므로(훅 환경·payload·데몬 파일 모두 확인), 처음 보는 스레드는 아래 순서로 연결한다.
  1. `codex resume <id>`로 시작한 TUI가 그 스레드 ID를 인자로 가진 경우 그 TUI.
  2. payload `cwd`와 작업 디렉터리가 같은 Codex TUI가 정확히 하나면 그 TUI.
  3. 그 외에는 데몬 제어 소켓의 연결 끝점(macOS `lsof -U`, Linux `ss -xp`)으로 이 데몬의 클라이언트인 TUI만 남긴다. 그중 2번 조건을 만족하는 TUI가 하나면 그 TUI다.
     아니면 **그 TUI가 시작하며 만든 스레드인지**로 정한다. TUI는 시작 직후(로컬 1~5초, 첫 프롬프트 전) 첫 스레드를 만들고, 스레드 ID(UUIDv7)에 생성 시각이 들어 있다.
     TUI 시작 후 20초 안에 생성됐고 그 사이에 알려진 다른 스레드가 없는 TUI가 정확히 하나일 때만 연결한다.
     알려진 스레드는 이름과 ID만으로 모은다(로드 중 잠금 파일, TUI 표식 파일, state DB `threads.id`). 출처가 놓친 스레드는 판정을 엄격하게 만들 뿐이다.
     같은 디렉터리에 TUI가 여럿이면 그중 하나여야 하고, 없으면(`codex --cd`) 이 데몬의 어떤 클라이언트든 된다.
  소켓 표를 읽지 못하거나, 시작이 겹치거나(같은 초 포함), `resume`·`fork`로 연 TUI이거나, 같은 디렉터리 여러 TUI 중 한 곳의 `/new`·`/resume` 스레드이거나, 스레드 ID가 없으면 다른 pane에 잘못 붙이지 않고 버린다.
  데몬 프로세스는 Codex CLI 관측에서 제외한다(도우미와 Python 없는 기본 조회 모두). 기본 추론 수준을 쓰면 state DB 값이 비어 있어 추론 수준은 표시하지 않는다.
  `input_tokens`는 캐시 포함이므로 미캐시 입력은 input − cached − write(0 미만은 0)로 계산하고, 압축 요청은 제외한다.
  창 크기는 `$CODEX_HOME/models_cache.json`의 `context_window` × `effective_context_window_percent`/100이다.
  추론 수준은 가장 높은 번호의 `$CODEX_HOME/state_*.sqlite`를 읽기 전용·0.2초 제한으로 열어 해당 스레드의 `reasoning_effort`·`model` 두 열만 읽는다. 비공개 형식이라 실패하면 생략한다.
  상세 수집을 켜면 귀속된 TUI의 app-server에 계정 한도를 요청한다. 사용률이 없는 시간 창은 표시하지 않는다.
- **AGY**: statusline 입력 JSON에서 화이트리스트만 남기고 이메일·대화 제목·transcript 경로·cwd·workspace·세션 ID는 버린다. `current_usage.input_tokens`는 미캐시 입력만 센다(로컬 데이터로 확인).
  quota는 AGY 내부 캐시 값이라 분 단위로 늦을 수 있다. 상세 수집 없이는 훅의 모델만 수집한다.
- **Grok Build**: `SessionStart`·`Stop`·`StopFailure` 훅 수신 때 `$GROK_HOME/sessions/*/<sessionId>/signals.json`(256 KB 이하)과 같은 폴더의 `usage.json`만 읽는다.
  검색은 64개까지, 세션 ID는 안전한 파일 이름일 때만 사용한다. 측정 전 기본값 0은 알 수 없음으로 처리한다. Grok 설정은 바꾸지 않는다.

### 프롬프트 캐시

여기서 캐시는 앱·원격 호스트의 캐시가 아니라 **LLM 공급자 서버의 프롬프트 캐시**다. 토큰 수는 마지막 요청 기준이며 적중률은 읽기 ÷ (미캐시 입력 + 읽기 + 쓰기)다.
TTL은 Claude만 제공한다. 마지막 turn의 `ephemeral_5m_input_tokens`·`ephemeral_1h_input_tokens` 중 0보다 큰 쪽을 쓰고 둘 다 있으면 1h로 본다.
만료 시각은 마지막 요청 시각 + TTL로 계산한 **추정**이다. 공급자가 더 일찍 비우거나, DGL이 관측하지 못한 요청이 캐시를 갱신할 수 있으므로 실제 캐시 상태를 보장하지 않는다. Codex·AGY·Grok은 TTL을 표시하지 않는다.

### 갱신 주기

| 데이터 | 갱신 계기 | 앱 반영 |
|---|---|---|
| Claude·Codex 작업 상태 | CLI별 백그라운드 조회 시작 간격 최소 4초 | 조회 완료 후 다음 poll(약 2초) |
| Claude 컨텍스트·한도·비용·캐시·구성·계정 | mod의 `session.measure`·`turn.complete`(최소 1초 간격 기록) | 기록 후 다음 poll(약 2초) |
| Claude 모델·추론 수준·경보 | mod, `PostModelSwitch`·도구 훅·`StopFailure` | 같음 |
| Codex 모델·토큰·컨텍스트·캐시 | `PostModelRequest`(요청 완료마다) | 같음 |
| Codex 추론 수준 | `SessionStart`·`UserPromptSubmit`·`PostModelRequest`·`Stop` 훅 때 state DB 조회 | 같음 |
| AGY 모델·컨텍스트·캐시·비용 | AGY가 statusline을 다시 그릴 때 | 같음 |
| AGY quota | AGY 내부 캐시 갱신 시(분 단위로 조사됨, 미검증) | 분 단위 |
| Grok 컨텍스트·모델·캐시·비용 | `SessionStart`·`Stop`·`StopFailure` 훅 | turn 종료 후 다음 poll |
| 초기화까지 남은 시간·캐시 경과 시간 | 앱이 `resets_at`·`last_at`으로 계산 | 화면 갱신(약 2초) |

같은 pane에서 같은 CLI 프로세스가 계속 확인되면, 조회가 늦어지거나 실패해도 마지막 정상 작업 상태를 최대 12초 동안 표시한다. 더 최근의 훅 상태를 우선하고 프로세스 종료·교체는 다음 관측에 반영한다.
프로세스 관측과 훅 알림 전달은 약 2초 간격이다. 선택한 계정 조회는 CLI 홈별로 결과를 공유하고 1분 안에는 다시 요청하지 않는다.
도우미는 값마다 관측 시각을 두고 더 새로운 값을 쓴다(같은 시각이면 mod 우선). 24시간 지난 상태 행은 정리한다.
CLI 프로세스 자체의 관측 유효 시간(10초)은 기존 규칙을 따른다.

## 상세 상태 수집 (선택)

설치할 때 기본 훅과 함께 Claude 플러그인, AGY 상태줄 또는 계정 사용 한도 조회를 선택할 수 있다. 설치 후에는 **관리 → 연동 설정 변경**에서 현재 선택을 확인한다. 바이브에서는 먼저 **연결 확인**을 누른다.
상세 수집만 끄려면 해당 항목의 체크를 풀고 **훅 설정 적용**을 누른다. 기본 이벤트 훅은 유지된다. **관리 → 훅 제거**는 기본 훅과 상세 수집을 모두 해제한다.

| CLI | 설치 시 변경 | 해제 시 |
|---|---|---|
| Claude Code 2.1.310 이상 | `~/.local/share/dgl-agent/v1/claude-mod/`(`.claude-plugin/plugin.json`·`hooks/hooks.json`·`hooks/register.ts`)를 만들고, `$CLAUDE_CONFIG_DIR/settings.json`(기본 `~/.claude/settings.json`)의 `env.CLAUDE_CODE_PLUGIN_DIRS`에 그 절대 경로를 플랫폼 경로 구분자로 덧붙인다. 기존 항목은 유지한다 | DGL 경로만 뺀다. 원래 없던 키나 `env` 객체는 다시 없앤다(원래 상태는 `claude-mod.json`에 저장) |
| AGY | `~/.gemini/antigravity-cli/settings.json`의 `statusLine`을 도우미 래퍼(`observer.py statusline --agent Agy --tmux …`)로 바꾼다. 원래 설정은 `statusline-Agy-v2.json`(0600)에 저장하며 기존 설치의 `statusline-Agy.json`도 읽는다. 실행할 기존 명령이 없으면 AGY 기본 줄을 표시한다 | 래퍼가 남아 있을 때 저장한 설정을 복원한다. 새 백업은 없던 키와 명시적인 `null`도 구별한다 |
| Codex·Grok Build | DGL 관측 DB에 선택한 CLI의 계정 한도 조회 동의를 기록한다. Codex는 `account/rateLimits/read`, Grok은 ACP의 `_x.ai/billing`을 사용한다 | 동의를 해제하고 한도 캐시를 비운다 |

AGY 래퍼는 stdin(최대 1 MB)을 한 번 읽어 화이트리스트를 기록한다(SQLite 대기 0.2초, 실패는 드러내지 않음).
저장한 원래 명령은 같은 stdin 바이트·환경·작업 폴더로 POSIX에서는 `sh -c`, Windows에서는 `cmd /c`로 실행하고 stdout 바이트와 종료 코드를 그대로 전달한다. 원래 명령은 기록과 동시에 시작한다.
원래 명령은 별도 프로세스 그룹에서 실행한다. 4.5초를 넘기면 그 그룹 전체(자식·백그라운드 작업 포함)를 종료하고 받은 출력까지 전달한 뒤 종료 코드 124를 낸다.
원래 명령의 `sh`가 끝났는데 백그라운드 작업이 stdout을 열어 두면 0.2초만 더 기다린 뒤 원래 종료 코드를 전달한다. 원래 명령이 없거나 꺼져 있으면 아무것도 출력하지 않고 0으로 끝난다.

저장한 원래 값이 있는데 DGL 래퍼나 mod 경로가 사라졌으면 사용자가 설정을 바꾼 것으로 보고 **사용자가 설정을 바꿔 상세 수집이 해제됨**으로 표시한다. 자동으로 다시 감싸지 않는다.
상세 수집 없이 재설치하거나 해제하면 저장 값을 지운다. 그 뒤 다시 선택하면 사용자의 새 설정을 감싼다.
설정 변경은 이미 실행 중인 CLI에 적용되지 않으므로 설치 후 CLI를 다시 시작한다. 앱은 CLI를 재시작하지 않는다.
검사 결과의 `status_collection`은 CLI별 지원·설치·교체 상태와 연동 종류를 표시한다. Codex와 Grok의 상세 수집 상태는 각 CLI의 계정 한도 조회 동의를 나타낸다. 도우미의 `install`과 `remove`에는 직전 검사의 `--token`과 변경에 동의한 CLI별 `--change-agent <Codex|Claude|Agy|Grok>`가 필요하다. `install`에서 그중 상세 수집할 CLI마다 `--status-agent`를 추가한다. `--status`는 명시한 변경 대상 전체에 상세 수집을 적용한다.
변경에는 기존 설치 잠금·내용 토큰 재검사·백업·원자 교체를 그대로 쓰며 AGY 설정과 저장 파일도 토큰에 포함한다.

## 수집·저장

- 기본 식별은 읽기 전용이다. `node`라는 이름, 화면·스피너·CPU·출력 중단으로 식별하거나 상태를 추정하지 않는다.
- Python이 없으면 POSIX `ps`와 tmux의 보수적인 실행 파일 식별만 제공한다. 연동 설치에는 Python **3.9 이상**이 필요하다.
- 도우미는 로그인 셸(`$SHELL -lc`)에서 실행하므로 `.zshrc`·`.bashrc`에만 넣은 PATH를 읽지 못한다. 그래서 `inspect`·`install`·`remove`·`serve`는 PATH 뒤에 `~/.local/bin`, npm·nvm·fnm·Volta·Bun·pnpm·asdf·mise의 기본 폴더, Homebrew와 `/usr/local/bin`을 덧붙여 CLI를 찾는다. 로그인 셸의 PATH에 있는 CLI를 우선한다. 훅과 AGY 상태줄 명령의 PATH는 바꾸지 않는다.
- 호스트의 **에이전트 연결**에서는 모든 CLI 버전을 동시에 조회하고 각각 8초까지 기다린다. 바이브는 프로젝트를 직접 열 때 설치된 CLI 중 연결 확인이 필요한 항목을 병렬로 검사한다. **연결 확인**과 훅 변경에서는 요청마다 선택한 CLI의 버전만 한 번 읽는다. 공용 도우미를 설치한 뒤에는 현재 프로젝트에서 연동 문제로 막힌 다른 CLI도 다시 검사한다. 실제 작업을 시작할 때 다시 조회한다. 시간 초과(`version_timeout`)는 CLI 없음(`missing`)·조회 실패(`failed`)·최소 버전 미달(`old`)·설정 파일 문제(`symlink`·`json`·`config`)와 구분한다.
- macOS에서 버전 조회가 시간 초과되고 실행 파일에 격리 속성이 있으면 첫 실행 승인 여부를 확인하도록 안내한다(`version_timeout_macos`). Python에 `os.getxattr`가 없으면 `/usr/bin/xattr -p`로 읽고, 속성을 확인할 수 없으면 일반 시간 초과로 표시한다. 호스트의 **에이전트 연결**에서는 CLI를 찾지 못하거나 버전을 읽지 못해도 이미 설치한 훅을 해제할 수 있다. 심볼릭 링크인 설정 파일은 변경하지 않는다.
- 선택 설치 위치: `~/.local/share/dgl-agent/v1/observer.py`, 관측 DB: 같은 폴더의 `events.sqlite`.
- 사용자 설정: `$CODEX_HOME/hooks.json`(기본 `~/.codex/hooks.json`), `$CLAUDE_CONFIG_DIR/settings.json`(기본 `~/.claude/settings.json`). 기존 inline Codex 설정을 덮어쓰지 않는다.
  Codex의 같은 계층에 inline `[hooks]`가 있으면 CLI가 두 소스를 병합하고 시작 시 경고할 수 있다.
- AGY: `~/.gemini/config/hooks.json`의 `dgl-observer-v1` 이름 아래에만 추가한다. 같은 이름의 사용자 훅과 충돌하면 덮어쓰지 않는다. 도구 이벤트는 matcher 그룹, 나머지는 직접 handler 형식을 사용하고 이벤트명 없는 입력을 위해 `record --event`를 사용한다. 기존 이벤트명이 포함된 `record` 명령 형식도 유지한다.
- Grok: `$GROK_HOME/hooks/dgl-observer-v1.json`(기본 `~/.grok/hooks/dgl-observer-v1.json`). 다른 JSON·TOML·Claude 호환 설정은 변경하지 않는다. Claude 호환 소스의 dgl 훅은 Grok 프로세스에서 Claude 이벤트로 수집하지 않는다.
- 설치 잠금(`install.lock`)은 설치가 끝나면 지운다. 중간에 강제 종료돼 5분 넘게 남은 잠금은 다음 설치·해제 때 정리한다.
- 설치 잠금, 설정 내용 토큰 재검사, 같은 폴더 임시 파일 교체, 권한 0600의 `.dgl-backup-*` 백업을 사용한다. 기존 훅과 함께 들어 있는 사용자 handler도 해제 시 보존한다.
- 상세 상태 수집을 선택한 경우에만 `$CLAUDE_CONFIG_DIR/settings.json`의 `env.CLAUDE_CODE_PLUGIN_DIRS`와 `~/.gemini/antigravity-cli/settings.json`의 `statusLine`을 바꾼다([상세 상태 수집](#상세-상태-수집-선택)).
- SQLite는 최대 2,048개 이벤트와 실행 주체별 최신 관측을 보관한다. 프롬프트·응답·도구 입력·명령·대화 파일은 저장하거나 앱으로 전송하지 않는다. 프로세스 명령줄은 CLI 진입점 식별 중 메모리에서만 사용한다.
- 상태 값은 같은 DB의 `status` 표에 실행 주체별로 보관하고 24시간 지나면 정리한다. 모델 선택·요청 완료처럼 상태만 바꾸는 훅(`PostModelSwitch`·`PostModelRequest`)은 이벤트·알림·수신 확인 이벤트를 만들지 않는다.
- 상태는 화이트리스트 필드만 저장한다. 이메일, 세션·대화 제목, transcript 경로, 프롬프트, 마지막 응답, 압축 요약, cwd·workspace 경로, 원시 세션·조직 ID, 메모리 파일 경로는 저장·전송하지 않는다.
  문자열은 128자(추론 수준 32자, 이름 64자), 한도 16개, 구성 24행으로 제한하고 범위를 벗어난 수치는 버린다. 앱도 같은 경계로 다시 검사해 잘못된 상태만 버리고 나머지 관측은 유지한다.
- transcript·Codex rollout·Grok `unified.jsonl` 같은 대화 파일과 대화 DB, 인증 정보 파일은 상태 수집에도 읽지 않는다.
  읽는 파일은 Codex `models_cache.json`·state DB의 세 열(`reasoning_effort`·`model`, 귀속 판정용 `id`), Grok 세션의 `signals.json`·`usage.json`, DGL mod가 쓴 파일뿐이다.
  Codex는 데몬 제어 소켓으로 로드된 스레드의 메타데이터를 조회한다. 대화 turn은 요청하지 않으며, 귀속 확인에 사용한 스레드 ID와 작업 디렉터리, 응답에 포함된 미리보기는 앱으로 보내지 않는다.
- 서버 소켓·서버 프로세스 시작 정보·패널·CLI PID/시작 정보로 실행을 구분한다. macOS `ps`의 경로 열 잘림을 피한다.
- 연결마다 별도의 SSH exec 채널 또는 로컬 자식 프로세스로 도우미를 한 번 실행해 두고, 약 2초마다 요청 한 줄·응답 한 줄로 순차 조회한다. 조회가 잠시 실패해도 직전 도우미 관측은 원래 조회 시각부터 10초간 유효하다. 유효한 결과가 없으면 tmux·`ps` 기본 조회를 사용한다. 시작에 실패한 도우미는 30초 뒤 다시 실행한다. 출력 구독이 없어도 수집하고 조회를 겹치지 않는다. 연결이 끊기면 관측을 즉시 무효화한다. 이벤트 누락 시 훅 기반 단계는 새 신호를 기다리고, 독립적인 CLI 상태 조회는 계속 반영한다.
- 최초 연결·재접속·DB 세대 변경은 기준선만 동기화한다. 과거 이벤트를 새 알림으로 재발송하지 않는다.
- 도우미는 오류·제한을 코드로만 보고하고, 화면 문구와 번역은 앱 문구 목록(`locales/*.json`)이 맡는다.

## 알림

Rust `Inbox::tick` 하나가 데스크톱과 Android의 모든 연결을 같은 규칙으로 집계한다. 같은 사용자/호스트·서버 이벤트의 여러 탭 수신을 중복 제거한다.
코어가 관측 중인 연결(Ready·Restoring·Selecting)의 스냅샷만 수집하며, 묶인 알림은 전송 시점에도 그 실행이 관측 중일 때만 OS에 보낸다.
앱 내 최근 이벤트는 실행 중 최대 100건이다. OS 전송은 같은 패널에서 2초 내 수신한 알림을 최신 이벤트로 묶는다.
이미 화면에서 읽은 이벤트는 이후 탭을 바꾸어도 OS에 뒤늦게 알리지 않는다.
앱이 전면이고 대상 패널이 보이면 OS 요청을 생략한다. 데스크톱과 Android 분할 그룹에서 실제 보이는 모든 연결의 패널도 포함한다. 좁은 창·최소 공간 부족 시 숨겨진 그룹은 제외한다.

바이브의 질문과 승인 요청도 같은 `Inbox`로 보낸다. 훅 이벤트가 아니라 실행기 DB에 열려 있는 승인 ID를 기준으로 하며, `NotificationSettings.questions`를 따른다. `Inbox::follow_vibe`가 호스트별로 읽고, 실행 중인 요청이 있으면 바이브 화면이 닫혀 있어도 약 5초마다 확인한다. 앱이 호스트를 처음 확인할 때 열려 있던 질문은 기준선으로만 둔다. 훅과 달리 재접속 후에도 답하지 않은 새 질문은 알린다. 답변이 끝난 알림은 읽음으로 바꾸고 전송하지 않는다. 묶음과 화면 표시 판단은 호스트가 아닌 대화 ID를 쓴다. 바이브가 실행한 CLI는 `TMUX`·`TMUX_PANE` 없이 시작하므로 훅 알림과 중복되지 않는다. [사용자 동작](VIBE.md#질문과-승인-알림).

바이브 알림 제목은 `Codex · 개발 서버 · 앱`처럼 에이전트, 호스트 별칭, 프로젝트 이름이다. 첫 메시지로 만드는 대화 이름과 질문 내용은 OS에 전달하지 않는다.
그 밖의 OS 알림 제목은 `Codex · 개발 서버 · 배포 · %3`처럼 에이전트 이름, DGL 호스트 별칭, 이벤트가 발생한 tmux 세션 이름, pane ID 순서로 표시한다. 세션 목록에 해당 ID가 없으면 이름 자리에 세션 ID를 표시한다.

- macOS: UserNotifications, 번들 ID `kim.jujin.dglc`. 패키지 `.app`에서 사용한다.
- Windows: ZIP판은 자체 AUMID·사용자 Start Menu 바로가기·COM 알림 활성화, Store MSIX판은 패키지 ID와 매니페스트 선언 활성화. [등록·실기 절차](WINDOWS.md#7-에이전트-알림).
- Linux: 세션 D-Bus의 freedesktop `org.freedesktop.Notifications`. `DBUS_SESSION_BUS_ADDRESS`가 없으면 OS 알림을 보내지 않는다. 실기 표시·클릭은 미검증([Linux 안내](LINUX.md)).
- Android: `agent-observations-v1` 알림 채널과 `POST_NOTIFICATIONS`. 알림 클릭 Intent에는 이벤트 ID만 전달한다. 알림 전용 포그라운드 서비스·푸시는 없다.

OS 권한 거부·집중 모드·프로세스 종료 때문에 표시가 보장되지는 않는다. 앱 내 이벤트는 유지된다.
Android는 앱 프로세스와 SSH 연결이 유지되는 동안만 수신한다. 백그라운드·화면 잠금 중에는 `keepConnectionsInBackground`(기본 켬)의 연결 유지 서비스가 SSH 연결을 지키는 동안만 받는다.

## 검증 범위

기본 회귀 검사는 합성 훅 입력·임시 HOME을 사용해 서비스별 이벤트 매핑, pane 귀속, 민감 필드 제외, 사용자 설정 보존·복원, 알림 중복 제거를 확인한다. 격리 SSH/tmux 검사는 합성 CLI를 실행해 연결·재연결과 대상 이동을 검사한다.

실제 CLI에서 수신한 훅과 버전별 상태 표본은 [검증 이력](HISTORY.md#에이전트-훅과-상태-관측)에 있다. Codex `PermissionRequest`·`Interrupt`·`SessionEnd`, Claude `StopFailure`, Grok 실제 계정, 원격 호스트와 OS 알림 실기 등은 [남은 작업](../TASKS.md)을 따른다.

## 재현

```sh
cargo test --locked -p dgl-core -p dgl-uniffi -p dgl-desktop
python3 -m unittest scripts.tests.test_agent_observer scripts.tests.test_windows_package -v
python3 scripts/integration.py --agent-home --tmux .tools/tmux-3.3a/tmux-3.3a/tmux --command sh -c 'cargo test --locked -p dgl-core --test ssh_integration -- --ignored --test-threads=1'
python3 scripts/integration.py --agent-home --tmux .tools/tmux-3.7c/tmux-3.7c/tmux --command sh -c 'cargo test --locked -p dgl-core --test ssh_integration -- --ignored --test-threads=1'
./gradlew :app:desktopTest :androidApp:assembleDebug :androidApp:lintDebug
./gradlew :androidApp:connectedDebugAndroidTest -Pandroid.testInstrumentationRunnerArguments.class=kim.jujin.dglc.AgentNotificationTest
python3 scripts/verify_agent_cli.py --agent Claude --interactive --report artifacts/agent-status/claude-cli.json
python3 scripts/verify_agent_cli.py --agent Codex --interactive --report artifacts/agent-status/codex-cli.json
```

상태 수집 검사는 임시 HOME만 사용하고 실제 `~/.claude`·`~/.codex`·`~/.gemini`·`~/.grok`을 바꾸지 않는다. `verify_agent_cli.py`는 상태 HUD 값을 확인하지 않는다.
실제 CLI 도구는 임시 HOME에 인증 파일을 0600으로 복사하고 종료 시 지운다. 사용자 설정·기존 CLI를 변경하지 않는다.
대화 본문 대신 이벤트 이름·종류만 보고서에 남긴다. Codex 신뢰 검토를 건너뛰는 옵션은 없다.
Kotlin/JVM 출력 대상은 17이다. 필요한 JDK는 [개발 안내](DEVELOPMENT.md)를 따른다.

Debug 데스크톱 패키지에서 `DGL_CANDIDATE_DIR`를 임시 디렉터리로, `DGL_NOTIFICATION_PROBE=1`로 실행하면
권한 요청 후 20초 뒤 합성 알림 1건을 보낸다. 클릭 시 대상 종료 안내가 나오고 SSH에 연결하지 않아야 한다.
이 probe는 Release 바이너리에 포함되지 않는다. OS 표시·클릭 확인이 끝나면 테스트 앱을 종료한다.

공식 근거: [Codex Hooks](https://learn.chatgpt.com/docs/hooks),
[Claude Hooks](https://code.claude.com/docs/en/hooks),
[Android 알림 권한](https://developer.android.com/develop/ui/compose/notifications/notification-permission),
[Apple 알림 권한](https://developer.apple.com/documentation/usernotifications/asking-permission-to-use-notifications),
[Windows 데스크톱 알림 활성화](https://learn.microsoft.com/en-us/windows/apps/design/shell/tiles-and-notifications/send-local-toast-desktop-cpp-wrl).

창 상태 버튼은 해당 창의 모든 pane 관측과 미확인 이벤트를 집계한다. 합쳐진 단일 창 세션 행도 같은 필터를 쓴다. 상세의 이동 버튼은 관측의 실제 pane을 선택한다.

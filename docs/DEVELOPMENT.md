# 개발·빌드·검사

저장소 루트에서 실행합니다. Windows 전용 환경은 [WINDOWS.md](WINDOWS.md), Linux는 [LINUX.md](LINUX.md)를 따릅니다.
현재 모듈은 [ARCHITECTURE.md](ARCHITECTURE.md), 도구별 역할은 [scripts/README.md](../scripts/README.md)에 있습니다.

## 도구

| 용도 | 저장소 기준 |
|---|---|
| 공통 스크립트 | Python 3.9 이상 |
| Rust | 1.98.1, `Cargo.lock` 사용 |
| Android | JDK 17, SDK 37 (compile)·36 (target), Build Tools 36.0.0, NDK 29.0.14206865 |
| Gradle | Wrapper 9.7.0, AGP 9.3.3, Kotlin 2.4.21, Compose 1.9.3 |
| 터미널 assets | Node.js/npm, CI Node.js 22.23.4, `web/package-lock.json` |
| macOS | Xcode 27.2 + Metal Toolchain, ARM64 검증 경로 |
| Linux | Ubuntu 24.04 x86_64, X11/Wayland 개발 라이브러리·Vulkan 드라이버([목록](LINUX.md)) |
| Windows | VS 2022 C++·Windows SDK·CMake, Rust MSVC x64, Python·Git |

Gradle은 현재 활성화된 Rust 툴체인의 `cargo`를 사용합니다. Android Studio에서도 위 Rust 버전을 활성화하거나 같은 툴체인 환경에서 Studio를 시작합니다.
Android 작업 전 `JAVA_HOME`을 JDK 17, `ANDROID_HOME`을 SDK 경로로 설정합니다.
Gradle daemon은 `gradle/gradle-daemon-jvm.properties`에 따라 JDK 25로 실행하며 없으면 Gradle이 내려받습니다.
앱·라이브러리 바이트코드 대상은 Java 17입니다.
macOS Rust GUI 빌드는 명령별 `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer`를 사용합니다.
Windows 앱만 빌드할 때 JDK·Android SDK는 필요하지 않습니다.

## Rust 빌드 캐시

앱 revision이 달라지면 이전 버전의 컴파일 결과가 `target/`에 남을 수 있습니다.
Android의 `build_rust_android.py`와 데스크톱의 `package_rust_mac.py`, `package_rust_linux.py`, `package_rust_windows.py`는 성공 후 [정리 도구](../scripts/prune_rust_cache.py)를 실행합니다.
Windows는 기존 결과물을 재사용하거나 `-Test`를 마친 뒤에도 정리합니다. 상위 디렉터리에 Cargo 표식이 없는 경우 표식이 있는 플랫폼 하위 디렉터리만 검사합니다.
Cargo 명령을 직접 사용하는 경우에는 빌드와 테스트를 한 묶음 마친 뒤 아래 명령으로 정리합니다.

```sh
python3 scripts/prune_rust_cache.py                          # 원본과 Vibe 사본 미리보기
python3 scripts/prune_rust_cache.py --apply                  # 검증된 대상 정리
python3 scripts/prune_rust_cache.py --worktrees-only         # Vibe 사본만 미리보기
python3 scripts/prune_rust_cache.py --worktrees-only --apply # 원본 target/을 그대로 두고 적용
```

### 원본 체크아웃

- 플랫폼·프로필별로 DGL의 라이브러리, 실행 파일, 각 테스트 등 종류별 최근 컴파일 결과 3개를 남깁니다. 증분 캐시도 종류별로 최근 3개를 보관하며 30분 이내에 생성·갱신한 결과는 추가로 보호합니다.
- 저장소의 기본 `target/`과 그 아래 `android/`, `dgl-run-build/`, `vibe-host/`, `vibe-cross/`에서 Cargo가 만든 디렉터리만 검사합니다. 외부 의존성, 최종 실행 파일과 배포 패키지, 별도로 지정한 외부 빌드 경로는 유지합니다.
- 다른 빌드가 사용 중이거나 구조를 확인할 수 없는 경로는 건너뜁니다. 정리 중 파일이 잠겨 있으면 다음 실행에서 다시 시도합니다.

### 종료된 DGL Vibe 사본

기본 체크아웃의 `main`에서 [사본 정리 도구](../scripts/prune_vibe_worktrees.py)가 `~/.local/share/dgl-vibe/v1/vibe.sqlite`를 읽기 전용으로 열고 `trees/<id>`, Git 등록 정보와 작업 기록을 대조합니다. 미리보기에는 사본 ID, 예상 정리 용량과 보존 사유가 나옵니다. 하드링크는 중복을 제외해 계산합니다. 파일 시스템의 블록 공유와 다른 프로세스의 쓰기로 실제 여유 공간 변화는 다를 수 있습니다.

1. 작업과 상위 실행이 모두 끝나고 대기 중인 적용·승인이 없는 `clean`·`applied`만 검사합니다. 원본과 Git 관리 경로, 양방향 포인터, 분리된 HEAD와 기준 커밋, 잠금 및 사용 중인 프로세스를 확인합니다. 다른 프로젝트와 수동 Worktree, 후속 작업이 참조하는 사본은 건드리지 않습니다.
2. Cargo 표식과 기존 잠금을 확인한 뒤 최근 30분간 사용 흔적이 없는 `target/debug/{deps,incremental,build,.fingerprint}` 안의 [식별 가능한 중간 파일](../scripts/rust_cache.py)만 정리합니다. 링크와 미확인 경로, 로그, 검증 결과, 배포물은 남깁니다. macOS의 폴더 변경 알림 전용 핸들은 해당 사본의 제거를 막습니다.
3. [사본 제거 검사](../scripts/vibe_worktree_git.py)는 미추적 파일, 인덱스, 삭제·이름 변경, 실행 권한, 바이너리까지 대조합니다. `applied`는 원본에 적용됐다는 뜻입니다. 실제 결과가 기록된 파일 목록·패치 해시와 일치하고 모든 변경 경로가 `main`에서 도달 가능한 같은 커밋에 있어야 제거합니다. 시작 시점의 미커밋 스냅샷도 별도로 한 커밋에서 확인합니다. 이후 `main`에서 다시 수정한 파일은 과거 커밋으로 검증할 수 있습니다.
4. 각 대화의 최신 실행에 표시되는 사본, 별도 커밋·설정·산출물이나 미확인 파일이 있는 사본은 남깁니다. 삭제 직전에 다시 검사하고 Git의 `worktree remove`를 사용합니다. 검증된 변경이 남은 `applied`에만 단일 `--force`를 사용합니다. Vibe의 과거 기록은 유지됩니다.

빌드 성공 후에도 같은 검사를 수행합니다. 정리 실패는 빌드 결과에 영향을 주지 않습니다. 사본 정리에는 POSIX의 디렉터리 잠금과 링크 추적 방지, `lsof`, `ps`가 필요합니다. Windows 등에서 이 검사를 할 수 없으면 사본은 그대로 두고 원본 캐시 정책을 유지합니다. 동시에 실행한 두 번째 정리는 건너뜁니다. 작업이 중단되면 같은 명령을 다시 실행하세요. 최근 갱신된 캐시는 30분이 지난 뒤 다시 검사합니다.

임시 Git 저장소와 SQLite DB를 사용한 검사는 `python3 -m unittest discover -s scripts/tests -p 'test_prune*.py' -v`로 실행합니다.

## 기본 검사

```sh
python3 scripts/check_prompt.py
python3 scripts/verify_wrapper.py
python3 scripts/generate_locales.py --check
python3 scripts/generate_ui_icons.py --check
python3 -m unittest discover -s scripts/tests -v
cargo test --locked -p dgl-core -p dgl-uniffi -p dgl-vibe
./gradlew :app:desktopTest
python3 scripts/verify_test_results.py --mode linux --output artifacts/jvm-tests.json
npm test --prefix web
```

`verify_test_results.py`는 `--mode linux|ssh`와 `--output`이 필수이며 `app/build/test-results/desktopTest`의
모든 지정 JVM 테스트를 대조합니다. `linux` 모드는 macOS에서도 쓰는 비 SSH 모드입니다.
JVM 테스트 이름을 바꾸거나 추가·삭제하면 이 검증기의 명시적 목록도 갱신합니다.

| 예상 결과 | 대상 | 이유 |
|---|---|---|
| Python skip | `test_agent_observer.py`의 Claude mod·Node 검사 | 설치된 Claude CLI 또는 TypeScript 실행을 지원하는 Node 필요 |
| JVM skip (`linux` 모드) | `IntegrationTest`, `RecoveryTest`, `PerformanceTest` | JVM 참조 엔진의 외부 SSH 환경 필요 |
| Rust ignore | `dgl-core` `--test ssh_integration` 전체 | `scripts/integration.py`의 격리 OpenSSH/tmux 필요 |
| Rust ignore | `dgl-core` `--test local_integration` | 격리 tmux 실행 파일을 `DGL_LOCAL_TMUX`로 지정해야 함 |
| Rust ignore | `dgl-desktop` `desktop_sftp_open_round_trip` | `scripts/integration.py`의 격리 OpenSSH 필요 |
| Rust ignore | `dgl-desktop` `project_editor_round_trip`·`import_live_ssh_session`·`leave_question_for_android` | 격리 OpenSSH와 임시 HOME 필요. 질문 인계는 `vibe_android_smoke.py --handoff`가 모의 CLI를 준비한 뒤 실행 |
| Rust ignore | `dgl-desktop` `keychain_roundtrip_and_delete` | 잠금 해제된 대화형 macOS Keychain 필요 |

skip·ignore 결과를 통과나 실기 검사로 보고하지 않습니다.

기본 `dgl-core` 검사에는 로컬 russh fixture로 중첩 인증서 보호 경로·패킷 크기 0 거부,
채널 열기/쓰기 정지 제한 시간·정상 전송·유휴 유지·즉시 종료·부분 입력 미재전송·이전 대상 거부·
호스트 키 불일치 시 인증 차단을 확인하는 회귀 검사가 포함됩니다. 외부 서버·sshd·개인 인증정보는 필요하지 않습니다.
15초 제한 자체를 검사하므로 해당 테스트는 실제 제한 시간만큼 대기합니다.

macOS 데스크톱까지 확인할 때:

```sh
DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer cargo test --locked --workspace
```

데스크톱 변경만 검사할 때는 같은 환경에서 `cargo test --locked -p dgl-desktop`을 실행합니다.
GPUI 검사는 실제 OS 표시와 Windows MSVC 빌드를 대신하지 않습니다.

`npm test --prefix web`은 `app/src/androidMain/assets/terminal/`의 커밋된 터미널 스크립트를 검사합니다.
`npm run bundle --prefix web`은 xterm 파일을 같은 디렉터리로 복사하며, CI는 번들 후 커밋본과 차이가 있으면 실패합니다.

기본은 위 기능·단위 검사이며 전체 Android API 계측과 장시간 자원 측정은 별도 선택입니다.
검증 범위·남은 한계는 [VALIDATION.md](VALIDATION.md), 변경별 실행 요약은 [HISTORY.md](HISTORY.md)에 둡니다.

### 바이브 실행기와 클라이언트

[Rust 호스트 실행기](../crates/dgl-vibe/src/main.rs)의 `serve`는 기존 SSH·Local 표준 입출력으로 요청을 받고, `manage`는 프로젝트별 tmux·psmux 세션에서 대기합니다. `worker`는 일회용 토큰으로 작업 하나를 맡습니다. `store.rs`와 `schema.sql`은 기존 v1 SQLite DB와 요청 처리 결과를 유지합니다. `host/`는 조회·변경·자동 검사, `jobs/`는 계획·승인·스케줄링, `editor.rs`와 `git.rs`는 파일과 변경 검토를 담당합니다.
`providers/`의 `Session`은 프로세스·훅 확인·중복 제거·제한 시간을 관리합니다. CLI별 형식은 `codex.rs`, `claude.rs`, `acp.rs`에 있습니다. 작업 중 메시지 전달, 세션 복제, 읽기 전용과 모델별 한도는 `providers::capabilities`에서 확인합니다.
[설치·시작 코드](../crates/dgl-core/agent/vibe.py)와 [공통 CLI 관측·훅 설정](../crates/dgl-core/agent/observer.py)은 호스트의 Python 3.9 이상을 사용합니다. Rust 실행기에 포함한 관측 코드를 격리 모드에서 호출합니다. 최초 설치와 CLI 설정 변경에는 각각 동의가 필요합니다. 이후 [실행기 업데이트](VIBE.md#실행기-업데이트)는 기기 설정을 따릅니다.

일반 Cargo 빌드는 빌드 머신용 실행기 한 개만 `target/vibe-host/`에 만들어 코어에 넣습니다. Android와 데스크톱 패키저는 [실행기 빌드 스크립트](../scripts/build_vibe_runners.py)로 macOS·Linux의 ARM64와 x86_64, Windows x64용 파일을 모두 준비합니다. Linux용은 musl 정적 링크를 사용합니다. 첫 빌드에서 Rustup으로 누락된 타깃을 추가하고, pip로 [버전과 해시가 고정된 도구](../scripts/vibe-build-tools.txt)를 `.tools/`에 설치합니다. Windows의 cargo-zigbuild는 `cargo install --locked`를 사용합니다. 빌드 캐시는 `target/vibe-cross/`, 내장할 파일은 `target/vibe-runners/`에 둡니다.
같은 실행기를 여러 기기용 앱에 넣으려면 신뢰할 수 있는 빌드에서 생성한 다섯 파일을 함께 사용하세요. `DGL_VIBE_RUNNERS_DIR`가 있으면 패키저가 도구 설치와 실행기 빌드를 건너뜁니다. 코어는 형식, CPU와 실행기 버전 표식을 검사하고 원본 SHA-256과 압축 파일을 내장합니다. 실행기 버전이 다른 묶음은 사용할 수 없습니다.

실행기 버전은 앱 버전과 별개이며 `yymmdd.build` 형식입니다. 빌드 번호는 날짜마다 1부터 시작합니다. `crates/dgl-vibe/Cargo.toml`에는 Cargo 형식에 맞춰 끝에 `.0`을 붙여 기록합니다. 실행기 소스·의존성·빌드 프로필을 바꿨으면 빌드 전에 `python3 scripts/vibe_runner_version.py --bump`를 실행하세요. 마지막 기록과 내용이 다를 때만 버전을 올리고 `Cargo.lock`과 `runner-source.sha256`을 함께 갱신합니다. 버전을 올리지 않으면 패키징과 Python 단위 검사가 실패합니다. Rust 툴체인 변경은 감지하지 못하므로 Rust를 올릴 때 확인하세요. 개발용 단일 실행기와 패키지용 실행기는 빌드 방식이 달라 버전이 같아도 파일이 다를 수 있습니다.

실행기의 `--version`은 `DGL-VIBE-RUNNER:<실행기 버전>!`을 출력합니다. 호스트에 앱과 일치하는 실행기가 없을 때만 시작 코드가 기존 파일의 해시를 디렉터리 이름과 대조하고 파일 안의 표식을 읽습니다. 다른 실행기를 실행해 버전을 조회하지 않습니다. [공통 코어](../crates/dgl-core/src/vibe/runner.rs)는 날짜와 빌드 번호를 숫자로 비교하고, 앱 버전 네 자리를 쓰던 이전 실행기는 항상 더 낮게 봅니다. 설치할 때는 계정별 `v1/install.lock`을 잡고 기존 버전을 다시 확인합니다. `python3 -m unittest scripts.tests.test_vibe.BootstrapTest scripts.tests.test_vibe_build`로 설치, 동시 실행, 전송 실패와 플랫폼별 묶음 준비를 검사합니다.

```sh
python3 scripts/build_vibe_runners.py
DGL_VIBE_RUNNERS_DIR="$PWD/target/vibe-runners" cargo test --locked -p dgl-core vibe
```

macOS·Linux에서 `cargo build --locked -p dgl-vibe --profile vibe` 후 `python3 scripts/benchmark_vibe_runner.py target/vibe/dgl-vibe`로 실행기 자체를 측정합니다. `--legacy <이전 runner.py 경로>`를 덧붙이면 같은 폴더에 나머지 모듈이 있는 이전 실행기도 측정합니다. 임시 HOME에 같은 파일을 배치해 무결성 검사를 거친 재시작(`verifiedStartup`)과 직접 실행(`startup`)의 첫 응답까지 각각 21회 측정합니다. 대화 5개와 이벤트 1,500개를 채운 뒤 질문·홈·대화 조회도 각 120회 측정합니다. 중앙값과 95백분위수는 ms 단위입니다. SSH 연결, 최초 설치 전송, 모델 호출은 제외합니다. `payloadBytes`는 모의 설치에 쓴 파일 묶음 크기이고 실제 앱의 압축 크기와 약간 다를 수 있습니다.
화면 변경은 [코어 API](CORE_API.md#바이브-채널), [사용 안내](VIBE.md)와 공통 번역을 함께 확인합니다.

```sh
cargo test --locked -p dgl-vibe
python3 -m unittest scripts.tests.test_vibe -v
python3 scripts/integration.py --agent-home --tmux-login-path --tmux .tools/tmux-3.7c/tmux-3.7c/tmux --command cargo test --locked -p dgl-core --test ssh_integration vibe_host_consent_and_handoff -- --ignored --exact
python3 scripts/integration.py --agent-home --tmux-login-path --tmux .tools/tmux-3.7c/tmux-3.7c/tmux --command cargo test --locked -p dgl-desktop vibe::tests::project_editor_round_trip -- --ignored --exact
python3 scripts/integration.py --agent-home --tmux-login-path --tmux .tools/tmux-3.7c/tmux-3.7c/tmux --command cargo test --locked -p dgl-desktop vibe::tests::import_live_ssh_session -- --ignored --exact
```

`cargo test`는 실행기 단위 검사와 Unix에서 모의 CLI를 쓰는 direct·Git 의존 그래프·20개 회귀 시나리오를 실행합니다. `test_vibe`는 실행기를 빌드하고 임시 HOME·저장소·모의 CLI와 독립 tmux 서버를 사용합니다. `DGL_VIBE_TEST_BINARY`를 지정하면 해당 파일을 설치해 검사합니다. tmux가 없으면 실제 tmux가 필요한 테스트는 skip입니다.

[오케스트레이션 측정과 비교 조건](../crates/dgl-vibe/BASELINE.md)은 실행기 검사 뒤 다음 명령으로 재현합니다. `--before <이전 실행기>`를 더하면 같은 입력으로 번갈아 실행합니다. `--git`도 CLI 응답은 모의합니다. `metrics.version=1`에서 `elapsedMs`는 경과 시간, `sumMs`는 작업별 누적 시간, `overlapMs`는 둘 이상 겹친 시간입니다. 대기 사유별 합은 병렬 작업 때문에 전체 경과를 넘을 수 있습니다. `complete=false` 또는 null인 수치는 최종 합계에서 제외합니다.

```sh
python3 -I crates/dgl-vibe/tests/compare_bench.py target/debug/dgl-vibe --repeat 3
python3 -I crates/dgl-vibe/tests/compare_bench.py target/debug/dgl-vibe --git --cases graph dirty followup --repeat 3
python3 -I crates/dgl-vibe/tests/compare_bench.py target/debug/dgl-vibe --scaling --repeat 5 --delay 250
python3 -I crates/dgl-vibe/src/jobs/worker/lifecycle.py target/debug/dgl-vibe --repeat 1
```

`scripts/tests/vibe_cli_fixture.py`는 [Codex App Server](https://developers.openai.com/codex/app-server/), [Claude Code의 질문과 권한](https://code.claude.com/docs/en/agent-sdk/user-input), ACP의 [도구 권한](https://agentclientprotocol.com/protocol/v1/tool-calls)과 [질문 양식](https://agentclientprotocol.com/protocol/v1/elicitation)을 모의합니다.
`LiveRunner`는 네 실행 파일의 초기화·모델 선택·훅 실행 시점, 첫 요청과 세션 복원, 질문·권한·스트림의 중복과 실제 쓰기 횟수를 대조합니다. 질문 대기 중 클라이언트를 종료하고 다시 연결해 실행·작업·질문 ID가 유지되는지 확인합니다. 같은 답변을 원래 요청 ID로 다시 보내면 이전 결과가 돌아오고, 새 요청 ID로 중복 제출하면 거절돼야 합니다. AGY의 모델 설정 옵션과 Grok Build의 모델 목록 경로를 각각 검사합니다. 첫 질문에서 중지한 뒤 같은 세션을 명시적으로 다시 열어 인증 만료를 주입합니다. 손상된 메시지, CLI 종료, 세션 로드 거부와 계획 승인 중 관리자 교체도 재현합니다.
모의 CLI는 받은 권한 모드를 기록합니다. 네 CLI의 새 대화와 복원에서 YOLO·자동 허용 인자를 대조하고, 읽기 전용 유지, root와 정책 거절 시 모드 강등, 계획 자동 시작과 한도 초과 승인, 실행 중 커밋한 파일의 보고를 검사합니다. 실제 CLI의 자동 검토 품질은 이 검사 범위에 포함되지 않습니다.
사용량 검사는 네 CLI의 한도 응답과 토큰 이벤트를 모의하고, 한도 거절 뒤 대체 에이전트가 같은 작업·폴더·변경 파일을 이어받는지, 초기화 뒤 원래 에이전트로 돌아가는지 확인합니다. 로그인 만료는 시작 전과 턴 도중을 나눠 검사하고, 고장 난 역할의 제외와 남은 역할이 없을 때의 직접 처리도 확인합니다. `scenario` 파일에 `claude:expired`처럼 쓰면 해당 CLI에만 적용됩니다. 테스트에서 모의 실행 파일을 지우면 `PATH`의 실제 CLI가 실행될 수 있으므로 실패하는 스크립트로 바꿔 놓으세요.
추가 메시지는 네 CLI에서 턴 도중, 답변 완료 직후, 수신 확인이 없는 경우로 나눠 한 번만 전달되는지 검사합니다. `/btw`는 작업과 동시에 답하고 후속 질문에 메인 세션 복제나 메인 기록 재전송 없이 최근 문답과 최신 진행 상황을 전달하는지 확인합니다. 재연결·에이전트 변경 뒤의 연속성과 일반 요청·다른 대화와의 분리도 검사합니다. 플랜 모드는 YOLO에서도 승인 전에 쓰기 권한을 받지 않는지 확인합니다. 모의 CLI의 결과이므로 AGY와 Grok Build의 실제 동작은 별도로 확인해야 합니다.
플랜 질문은 `scenario=interview`에서 네 가지 모의 CLI로 검사합니다. 재접속 뒤에도 같은 선택지가 보이는지, 잘못된 답변과 중복 제출을 거절하는지, CLI가 계획을 제출해도 사용자가 승인한 뒤 한 번만 실행하는지 확인합니다. 데스크톱 GPUI와 Android 공유 Compose 검사에서는 단일·복수 선택과 전송할 명령을 확인합니다.

협업 단계 3은 `scenario=crew`로 검사합니다. 모의 CLI가 먼저 답하고 하위 에이전트는 나중에 끝내며, 그때까지 요청이 완료되지 않는지, 늦은 보고·토큰 합계·하위 에이전트 표시가 맞는지, 나머지 단계에서 차단 인자를 받는지 확인합니다. 실제 울트라코드와 Codex `ultra` 실행은 이 검사 범위에 포함되지 않습니다.
Rust 단위 검사에서는 동시에 같은 작업 토큰을 소비하는 경우와 이전 토큰의 쓰기, 잘못된 턴·권한 범위, 중단된 작업의 늦은 답변을 검사합니다. 장시간 대기 없이 임시 DB의 상태 갱신 시각을 옮겨 관리자 복구를 확인합니다.

Codex 0.180.0은 스레드를 시작하거나 복원할 때 [시작 훅을 예약](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/core/src/session/session.rs#L2369-L2406)하고 [첫 턴에서 실행](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/core/src/session/turn.rs#L412-L418)합니다. 모의 CLI도 `turn/start`까지 훅을 실행하지 않습니다. `LiveRunner`에서 설치·검사만으로는 턴을 보내지 않는지, 훅의 신뢰를 철회하면 작업이 차단되는지, 실제 훅 응답이 빠지면 결과를 버리는지 확인합니다.

AGY 1.6.0은 [새 대화의 시작 훅과 매번 실행하는 모델 호출 직전 훅](https://antigravity.google/docs/hooks/?tab=cli)을 구분합니다. 모의 CLI는 세션 생성과 복원에는 훅을 보내지 않고 `session/prompt` 뒤에 각각 `SessionStart`와 `PreInvocation`을 보냅니다. 연결 확인 시 요청이 없는지, 다른 대화 유형의 훅이나 이전 대화의 출력으로 검사를 통과할 수 없는지 확인합니다.

Codex 파일 권한 형식은 `codex app-server generate-json-schema --experimental --out <임시 폴더>`가 생성한 `PermissionsRequestApprovalParams.json`에서 확인할 수 있습니다. `permissions_must_show_concrete_scope_even_with_nullable_fields`는 명시적인 파일 경로와 함께 전달된 `entries: null` 또는 `globScanMaxDepth: null`을 검사합니다. 경로가 없거나 알 수 없는 필드, glob 또는 탐색 깊이가 지정된 파일 권한은 부여하지 않습니다.

Claude Code의 macOS 네이티브 설치는 `~/.local/share/claude/versions` 바로 아래에 실행 파일이 있거나 해당 버전 링크가 같은 버전의 `bundles/…/claude.app/Contents/MacOS/claude`를 가리킬 때 인식합니다. Rust 단위 검사는 임시 링크로 설치 방식을 판별하고, 미승인·사용 중 업데이트를 차단하는지 확인합니다.

계획 검사는 제공자 응답을 주입해 분기·합류와 실패, 차수별 이름 재사용, 순환·누락 참조, 재배정·계획 수정 후 이전 승인 거절을 확인합니다. 동시 3개와 누적 16개의 경계 및 각 한도 초과를 따로 검사합니다.
경합 검사는 독립 SQLite 연결에서 같은 계획의 승인·재배정, 같은 파일의 저장과 작업 선점을 동시에 시도합니다. 진행 중인 쓰기와 충돌하는 저장을 거절하고 변경 검토가 실제 Git 인덱스를 건드리지 않는지 확인합니다. 외부 프로세스가 최종 확인과 파일 교체 사이에 쓴 내용은 덮어쓸 수 있습니다. [저장 범위와 권한](SECURITY.md#바이브의-저장-범위와-권한)을 참고하세요.

`vibe_host_consent_and_handoff`는 격리 SSH 계정에서 설치 동의와 두 연결 간 대화 복원을 확인합니다. 첫 연결의 응답 방향을 막고 호스트에서 저장을 확인한 뒤 연결을 끊습니다. 재접속 후 이전 버전 거부, 결과 불확실 표시, 두 번째 연결과 파일 리비전 일치 여부를 확인합니다. 임시 DB에 이벤트 301건을 넣고 홈 요약과 전체 본문, 홈·대화의 이전 페이지, 대화 선택과 전송 확인 값도 대조합니다.
`project_editor_round_trip`은 GPUI에서 같은 방식으로 실행기를 설치하고 SSH 계정의 홈에서 폴더를 선택합니다. 등록을 확정하기 전에는 프로젝트가 생기지 않는지 확인합니다. 등록 후에는 `@` 검색·삽입과 전송 확인 값 보존, 다국어 파일 저장과 외부 수정 시 충돌 비교를 확인합니다.
`import_live_ssh_session`은 격리된 tmux에서 실행 중인 세션을 수동 모드 메뉴와 바이브 프로젝트 등록 창 양쪽에서 불러옵니다. 작업 폴더·Git 루트 감지, 기존 프로젝트와 탭 재사용, pane의 프로세스 유지를 확인합니다.
일반 GPUI 검사와 JVM의 `WorkspaceTest`·`VibeWorkspaceTest`에서는 전용 확인 연결에서 탭으로 전환할 때 이전 요청의 응답을 버리는지 확인합니다. 유휴 60초는 시계를 조절해 검사합니다. 수동 모드, 닫힌 탭, 새 연결에서의 초안과 미저장 편집본도 확인합니다. Android에서는 앱이 백그라운드로 갈 때 구독을 멈추고 모델 선택 창이 포커스를 가져갈 때는 배정 요청이 전달되어야 합니다.

`LiveRunner`는 기존 훅이 있는 새 프로젝트에서 별도 연결 확인이나 시험 메시지 없이 모델과 역할을 저장하는지 검사합니다. GPUI의 `settings_geometry_survives_agent_results_and_model_selection`은 400×300부터 1440×900까지 다섯 창 크기에서 확인 결과 수신, 훅 검토, 모델 선택과 카테고리 이동 전후의 패널과 버튼 위치를 비교합니다. JVM의 `agentDiscoveryKeepsTheDraftAndUpdatesTheOpenPicker`는 모델 선택 중에 확인이 끝나도 초안이 남는지 검사합니다.
macOS에서 오프라인 Metal 컴파일러가 없으면 `-p dgl-desktop` 다음에 `--features gpui/runtime_shaders`를 추가합니다.
psmux 응답 fixture, 실제 Windows 실행, 실제 로그인·유료 모델 호출, Android 실기 인계는 서로 다른 검증 범위입니다.

화면 검사는 디버그 빌드와 계측용 데이터로 시작합니다. 두 화면은 `androidApp/src/androidTest/assets/vibe.json`의 같은 모델을 읽습니다.
데스크톱은 `DGL_VIBE_SAMPLE=chat`을 지정해 디버그 실행 파일을 시작합니다. `intro`, `home`, `projects`, `settings`, `roles`, `collaboration`, `models`, `tasks`, `files`, `edit`, `conflict`, `changes`, `usage`, 에이전트 간 대화 카드가 있는 `team`, 협업 단계 선택창을 여는 `levels`, 추가 메시지와 `/btw`, 승인할 계획이 있는 `plan`도 선택할 수 있습니다.
수동 모드는 `manual`, `sftp`, 터미널과 SFTP를 나란히 놓은 `split`으로 확인합니다. 터미널은 `fixtures/psmux`의 모의 응답을, 파일 목록은 메모리 데이터를 사용하며 Python 3이 필요합니다.
`DGL_VIBE_WIDTH`, `DGL_VIBE_HEIGHT`, `DGL_VIBE_LANG`, `DGL_VIBE_THEME`로 크기와 언어·테마를 지정합니다. 샘플 공급자는 릴리스에서 제외합니다.
400×300에서 터미널과 로그를 열고 닫아 전송·중지 버튼을 확인합니다. Tab과 Shift+Tab으로 도구 모음 양 끝까지 이동하고 삭제 확인창에서 초기 선택이 취소인지, Esc로 원래 버튼에 돌아오는지 확인합니다. GPUI의 `compact_` 검사와 `vibe_confirmation_exposes_only_its_actions_and_follows_keyboard_focus`는 위치·포커스와 AccessKit의 버튼 이름·동작을 확인합니다.

IDE 배치만 확인하려면 실행 중인 전용 API 36 AVD에서 메모리 표본 검사를 선택합니다. 이 경로는 격리 SSH나 실제 CLI를 사용하지 않습니다. 원본 Debug APK와 계측 APK가 필요합니다.

```sh
ANDROID_SERIAL=emulator-5580 python3 scripts/vibe_android_smoke.py --sample-only --width 390 --theme dark
```

`--theme light` 또는 `--theme dark`와 아래 폭을 조합할 수 있습니다. 결과는 `artifacts/vibe-ux/android/ide/`에 저장합니다. 휴대폰 하단 다섯 항목과 더보기, 설정을 닫은 뒤 초안, IME 위 포커스, 파일 참조 후 편집기, 넓은 화면의 도구 창 접기와 복원, 마지막 파일을 닫은 뒤 대화 초안을 확인합니다.

이미 빌드된 원본 Debug APK와 계측 APK, 실행 중인 전용 `Dgl_API36`에서 다음 검사를 실행합니다. 실제 에뮬레이터 일련번호로 `ANDROID_SERIAL`을 지정하세요.

```sh
ANDROID_SERIAL=emulator-5580 python3 scripts/integration.py --agent-home --tmux-login-path --tmux .tools/tmux-3.7c/tmux-3.7c/tmux --command python3 scripts/vibe_android_smoke.py
```

첫 단계는 메모리 샘플에서 승인·변경·편집 화면과 키보드를 확인합니다. 두 번째 단계는 임시 SSH 호스트에 준비한 대화와 예제 코드를 열고 Compose 편집기로 저장한 바이트를 호스트에서 대조합니다.
이어서 프로젝트 터미널의 시작 경로와 입력한 명령의 출력을 호스트 tmux에서 확인합니다.
대화와 도구 결과는 검사 데이터입니다. 유료 CLI를 호출하지 않습니다. 결과는 `artifacts/vibe-ux/android/integrated/<폭>dp-<언어>/`에 기록합니다.
명령 끝에 `--width 320`처럼 너비 하나를 지정합니다. 기본값 390은 `AndroidVibeTest` 전체를 실행하며 다른 너비는 `overviewApprovalAndReadOnlyEditor`만 실행합니다. 각 프로필에서 캡처 크기와 IME 위의 입력 포커스, 입력란·중지 버튼의 48dp 터치 영역을 검사합니다.

| 크기(dp) | 언어·테마 | 추가 검사 |
|---|---|---|
| 320×640 | 한국어 라이트 | 키보드를 열고 가로·세로 회전 후 초안과 포커스 유지 |
| 390×852 | 영어 다크 | 회전, 질문 답변, 오프라인에서 재실행 차단, 복구 후 취소와 명시적 재실행 |
| 720×900 | 영어 다크 | 프로젝트 시트, 화면 재생성, 미저장 편집본과 외부 변경 비교 |
| 900×700 | 일본어 다크 | 코드와 대화 나란히 표시 |
| 1240×860 | 한국어 라이트 | 파일 탐색·코드·대화와 로그 패널 |

전용 AVD의 표시 크기·밀도와 키보드 설정은 종료 시 복원합니다. Android 표본만 확인하려면 `AndroidVibeTest`를 단독 실행하고 `language`에 `ko`, `en`, `ja` 중 하나를 전달합니다.
분할 화면에서는 `overviewApprovalAndReadOnlyEditor`에 `-e dgl.vibe.ime true`를 전달하고 샘플 홈에서 시스템 설정과 화면을 나눕니다. 앱이 분할 상태인 동안 대화 입력과 중지 버튼, 승인·변경·편집 화면을 확인합니다. Android 접근성 노드와 GPUI AccessKit 트리 검사는 실제 TalkBack·VoiceOver 음성 확인과 구분합니다.
`AndroidVibeTest#homeLogsOpenTheSourceChatOnTwoHosts`는 같은 이벤트 번호를 보내는 두 모의 호스트에서 문제·기록 탭, 미리보기 이후 본문 검색, 전체 보기·복사, 조건 초기화와 이전 페이지를 검사합니다. 각 행에서 원래 대화로 이동한 뒤 뒤로 돌아옵니다. 390dp에서는 전체 목록을, 900×700dp에서는 `-e dgl.vibe.dock true`로 패널 접기와 다시 펼치기도 검사합니다.
`AndroidVibeTest#fileReferencesKeepTheDraftLocalAndRespectIme`는 모의 호스트에 검색어가 전달되지 않는지 확인합니다. 선택 영역의 취소와 복원, 방향키와 Enter, 공백 경로, Android 입력 연결을 통한 한글·일본어 조합, 프로젝트 전환 시 늦은 응답을 검사합니다. 실제 키보드 앱별 조작은 별도 인수 대상입니다.
`AndroidVibeTest#sendTouchDeliversTheComposingWordOnceWithAndWithoutTheKeyboard`는 키보드가 열린 상태와 닫힌 상태에서 한글을 조합하는 중에 **보내기**를 두 번 터치해 한 번만 전송되는지 확인합니다. 설치된 키보드로 입력한 글자도 한 번 전송해 대조하지만, 조합이 남는지는 키보드 언어팩에 따라 다르므로 실제 한글 자판 확인을 대신하지 않습니다.
`AndroidVibeTest#taskGraphAndListUseTheSameDetailsLogsAndApproval`은 모의 호스트에서 그래프와 목록을 차례로 선택하고 작업별 로그와 모델 재배정 뒤 승인 ID·리비전을 대조합니다. 390dp에서는 접힌 그래프를 펼치고 900×700dp에서는 열린 그래프에서 시작합니다. GPUI는 `task_graph_list_tree_and_both_logs_select_the_same_job`과 `reassignment_tracks_the_selected_job_and_rejects_a_superseded_plan`으로 같은 선택과 승인 변경을 검사합니다.
`AndroidVibeTest#messageAndTaskBlocksKeepScrollAndFocusDuringApproval`은 390dp와 900×700dp에서 대화와 선택한 작업 결과의 표·코드 복사·파일 열기, 도구 출력 펼침·복사를 확인합니다. 메시지 1,500건을 넣고 과거 행을 읽을 때 새 출력과 승인이 도착해도 행의 화면 좌표와 입력 초안·포커스가 유지되는지 대조합니다.
`AndroidVibeTest#questionAndRetryRequireExplicitAnswersAfterRecovery`는 대화의 진행 표시에서 질문을 열고 답변한 뒤 작업 중·응답 작성 중 표시와 연결 단절 시 표시 해제를 확인합니다. GPUI의 `chat_progress_stays_visible_and_links_to_the_current_request_or_tasks`는 다른 에이전트의 실행 여부에 따른 막대 동작과 승인·작업 현황 바로가기를 검사합니다.
`androidApp/src/androidTest/assets/vibe-message.json`은 코어 파싱 결과와 GPUI·JVM·Android 표시를 대조하는 공통 표본입니다. GPUI에서는 이전 페이지를 추가할 때와 작업 결과 위에 승인 카드가 나타날 때도 읽던 위치를 검사합니다.
샘플만 실행할 때 320·390dp에서는 `-e dgl.vibe.ime true -e dgl.vibe.rotate true`로 회전을, 720dp에서는 `-e dgl.vibe.sheet true`로 시트·Activity 재생성·저장 충돌을 검사합니다.
900×700dp에서는 `-e dgl.vibe.first true`로 새 대화의 모델·추론 수준과 협업 단계 선택, 첫 요청 본문과 다음 대화의 기본값 복원을 검사합니다. 이 옵션은 메모리 샘플에서 별도로 실행합니다.
데스크톱 1240×800·1440×900·840×600·400×300과 Android 320·390·720·900·1240dp에서 화면을 비교합니다. 실제 계정이나 사용자 대화는 캡처하지 않습니다.

#### 데스크톱에서 Android로 질문 인계

GPUI 검사 환경과 전용 API 36 AVD에서 실행합니다. `--handoff`는 390dp의 `overviewApprovalAndReadOnlyEditor` 한 건을 실행합니다.

```sh
ANDROID_SERIAL=emulator-5580 python3 scripts/integration.py --agent-home --tmux-login-path --tmux .tools/tmux-3.7c/tmux-3.7c/tmux --command python3 scripts/vibe_android_smoke.py --handoff
```

1. 임시 로그인 경로에 네 CLI의 모의 실행 파일을 둡니다. GPUI의 `leave_question_for_android`가 SSH에서 실행기·모의 Codex 훅을 설치하고 모델과 추론 수준을 고른 뒤 첫 요청을 보냅니다.
2. GPUI 검사 프로세스가 끝나면 호스트에서 대화·실행·작업·질문 ID와 미응답 상태를 확인합니다. Android가 같은 SSH 계정에서 질문에 답하고 파일 쓰기를 한 번 승인합니다.
3. 원래 작업의 완료 상태와 질문·권한 응답, 호스트 이벤트 순서, 모의 CLI에서 받은 요청·답변·파일 쓰기 횟수와 파일 내용을 대조합니다. 화면과 계측 결과는 `artifacts/vibe-ux/android/integrated/handoff/`에 둡니다.

실기 인수에서는 사용자가 허용한 계정과 CLI만 대상으로 합니다.

- 제공자별 버전, 설치 방식, 로그인 확인, 훅 실행과 Codex 신뢰, 모델 선택, 질문·권한의 거절과 한 번 승인, 결과 수신을 구분합니다. 업데이트는 별도 승인 후 실행하고 변경된 버전에서 다시 검사합니다.
- 질문 대기 중 데스크톱을 종료하고 Android 실기에서 같은 호스트 계정으로 접속해 답합니다. 데스크톱을 다시 열어 양쪽 모두 원래 작업에 답변과 최종 결과가 한 번씩만 보이는지 확인합니다.
- 계정·세션 식별자, 경로, 대화, CLI 진단 원문은 남기지 않습니다. Windows는 [관리자 인수](WINDOWS.md#바이브-관리자-인수)를 따릅니다.

### 스낵바 API

Rust 데스크톱은 `SnackbarState::show_snackbar(message)`가 기본 5초이고,
`show_snackbar_with_duration(message, duration)`으로 `SnackbarDuration::{Short, Normal, Long, Indefinite}`
(3초·5초·10초·영구) 또는 `SnackbarDuration::Millis(ms)`를 지정합니다.
터미널 안내는 `SnackbarRequest`에 문구·심각도·표시 시간을 담습니다. 연결 복구를 기다리는 동안은 게이지를 멈추고, 해소되면 반투명 상태에서 지정한 시간 동안 표시합니다.

Kotlin의 연결별 `inputNotice: SnackbarState`는 `show(message)` 또는 `show(message, duration)`으로
같은 네 프리셋을 받으며, `show(message, durationMs = 7500)`처럼 밀리초를 직접 지정할 수 있습니다.
밀리초 0은 즉시 종료, 음수는 허용하지 않습니다. 영구 노출은 `Indefinite`로 지정하고 게이지를 만들지 않습니다.
기존 호출부에는 영구 노출을 배정하지 않습니다. 문구 비교 대신 호출 지점에서 프리셋을 정합니다.
Android 일반 오류의 `notice` 대화상자는 별도 경로입니다.

### UI 번역

UI 문구는 `locales/<언어>.json`과 실행기용 `crates/dgl-core/locales/<언어>.json`의 `{"영역.의미": "문구"}` 목록이며 Rust·Kotlin이 함께 씁니다.
`en.json`이 전체 키의 기준이고, 나머지 언어도 같은 키를 모두 가져야 합니다.
키는 `host.invalid_port`처럼 소문자·숫자·`_`를 점으로 구분하고, 첫 부분은 화면 영역(`host`, `sync`, `workspace`,
여러 화면이 함께 쓰면 `common`)입니다. 각 파일의 `language.name`은 언어 선택 화면에 쓰는 자기 언어 이름입니다.

표시 문구는 `t("키")`, 번호 자리표시자(`{0}` 등)가 있는 문구는 `tr!`(Rust)/`tr`(Kotlin)를 사용합니다.
상태 문구를 저장했다가 화면에서 번역할 때도 키를 저장합니다. 완성된 사용자 문자열에는 번역을 적용하지 않습니다.
찾는 순서는 선택 언어 → 영어 → 키 자체입니다. 엔진 단독 검사에서는 `configure` 전 기본값이 한국어입니다.

문구를 추가·수정한 뒤 `python3 scripts/generate_locales.py`로 `crates/dgl-core/src/i18n_catalog.rs`와
`app/src/commonMain/kotlin/kim/jujin/dglc/core/UiCatalog.kt`를 다시 생성합니다. `--check`는 키 형식·정렬,
언어별 키 누락·추가·빈 문구·자리표시자, 소스의 없는 키와 쓰지 않는 키, 생성 파일 일치를 검사합니다.
언어를 추가할 때는 두 폴더에 `<코드>.json`을 만들고 생성기의 `LANGUAGES`에 코드를 넣은 뒤 생성기를 실행합니다.

언어 선택은 `preferences.language`의 `system` 또는 지원 언어 코드입니다. 예전 설정과 알 수 없는 값은 `system`으로 해석하고,
시스템 언어가 지원 목록에 없으면 영어를 씁니다. tmux 명령·에러 코드·원격 터미널 바이트는 언어와 무관하게 유지합니다.

### UI 아이콘

공통 SVG 원본과 도형 규칙은 [UI 아이콘 안내](../assets/ui-icons/README.md)에 있습니다.
`scripts/generate_ui_icons.py`로 Compose `ImageVector`와 Rust 포함 목록을 생성합니다.
`--check`는 SVG 형식과 생성물 일치를 검사합니다. 일반 빌드에는 생성 도구·외부 SVG 파일이 필요하지 않습니다.

### 격리 Local 검사

```sh
DGL_LOCAL_TMUX=/absolute/path/to/tmux cargo test --locked -p dgl-core --test local_integration -- --ignored
```

독립 `-L` socket과 `/dev/null` 설정을 사용하며 사용자 기본 tmux 서버를 건드리지 않습니다.
첫 화면 크기·캡처 횟수, 세션 전환과 이전 대상 입력 거부, 외부 크기 변경과 캡처 중 pane 종료를 확인합니다.
붙여넣기 버퍼 변경 알림은 tmux 3.4 이상에서 확인하고 3.3a에서는 알림이 없어도 같은 세션의 입력이 유지되는지 확인합니다.
상대 경로 미리보기는 두 pane 중 선택한 쪽의 작업 디렉터리를 사용하고 사라진 pane에서는 중단하는지 검사합니다.
일반 검사에서 이 테스트의 ignore는 통과로 계산하지 않습니다. psmux 프레임·세션별 ID·캡처 fixture는
공통 코어 단위 검사에서 실행합니다. 실제 Windows psmux·DPAPI·GUI는 사용자 담당입니다.

### 터미널 결과 미리보기 확인

저장소 루트의 POSIX 셸에서 아래 출력을 만들면 실제 AI 요청 없이도 [파일 미리보기](USAGE.md#터미널-링크와-파일-미리보기)를 확인할 수 있습니다.

```sh
printf 'assets/app-icon/preview-sizes.png\nREADME.md:13\n'
printf '\033]8;;file://%s/assets/app-icon/linux-256.png\033\\아이콘 보기\033]8;;\033\\\n' "$PWD"
printf '\033]8;;https://ddal.ggak.life\033\\DGL\033]8;;\033\\\n'
```

첫 두 줄은 상대 경로와 줄 번호, 뒤 두 줄은 문구 안에 주소를 넣은 OSC 8 링크입니다.
데스크톱에서 ⌘/Ctrl+클릭, Android에서 앞 두 줄은 길게 누르고 뒤 두 줄은 탭한 뒤 PNG 확대·축소, README의 강조 줄, 브라우저에 전달하기 전의 주소를 확인합니다.
Android에서 링크 문구를 탭하면 키보드를 열지 않고 실제 주소와 열기·복사만 표시합니다. 길게 누르면 표시 문구도 복사할 수 있습니다.
같은 pane에 재부착한 뒤 주소가 남는지는 tmux 버전과 화면 복원 방식에 따라 다릅니다. 파일을 자동으로 열거나 셸에 입력이 전송되면 안 됩니다.

## Android 빌드

Android Studio에서는 저장소 루트를 열고 `androidApp`을 실행합니다. SDK Manager에서
NDK (Side by side) `29.0.14206865`를 설치합니다. Gradle은 Studio가 선택한 SDK·NDK 경로를
Rust 빌드에 전달합니다. Windows에서도 같은 작업을 사용하며 Python 3, Rust MSVC 호스트와
Visual Studio C++ Build Tools가 필요합니다. 아래 Android Rust 타깃 네 개도 설치해야 합니다.

```sh
export RUSTUP_TOOLCHAIN=1.98.1
rustup target add --toolchain 1.98.1 aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
npm ci --prefix web --ignore-scripts --no-audit
npm run bundle --prefix web
./gradlew :androidApp:assembleDebug :androidApp:assembleRelease :androidApp:lintDebug
python3 scripts/collect_rust_android.py
```

Gradle의 Rust 작업은 `scripts/build_rust_android.py`로 네 ABI를 빌드합니다.
`dglEngine` 선택 속성은 제거되어 전달하면 실패합니다.
Debug APK는 `androidApp/build/outputs/apk/debug/androidApp-debug.apk` 하나를 사용합니다.
검사·배포 스크립트는 이 원본을 검증하고 APK 복사본을 만들지 않습니다. Release APK는
서명 환경변수가 없으면 `androidApp/build/outputs/apk/release/androidApp-release-unsigned.apk`이며 미서명입니다.
Release는 R8 코드·리소스 축소·최적화·난독화를 모두 켭니다. Google Play는 세 항목 각각 25% 이상을 요구하며,
`android analyze <aab>`(SDK cmdline-tools)로 Play와 같은 수치를 미리 확인합니다. keep 규칙은 `androidApp/proguard-rules.pro`에
JNA·UniFFI 바인딩과 검사기가 이름으로 확인하는 Rust 진입 클래스용으로만 둡니다. 저장 JSON은 kotlinx.serialization이
컴파일 시점 문자열로 이름을 기록하므로 난독화의 영향을 받지 않습니다. `-adaptclassstrings`는 추가하지 않고, 바인딩을 리플렉션으로
새로 노출하면 keep 규칙을 함께 갱신합니다. AAB에는 mapping 파일이 포함되어 Play Console이 스택을 복원하며, 다른 경로로 받은 스택은
`androidApp/build/outputs/mapping/release/mapping.txt`와 SDK `retrace`로 복원합니다.
앱 ID는 `kim.jujin.dglc`입니다. versionName과 versionCode는 [앱 버전 관리](#앱-버전-관리)의 규칙으로 정합니다.

### Google Play 내부 테스트 수동 배포

[Publish DGL internal test](../.github/workflows/publish-google-play-internal.yml)는 `workflow_dispatch`로만
실행합니다. GitHub Actions에서 해당 workflow → **Run workflow** → `main`을 선택하면
기본 검사·release lint·서명된 AAB 생성·서명 검증 후 `kim.jujin.dglc`의 `internal` 트랙에 게시합니다.
빌드·보안 검사·Windows 빌드를 포함한 모든 workflow는 `workflow_dispatch`로만 수동 실행합니다.

GitHub 저장소의 **Settings → Environments → google-play**에 다음 secrets를 등록합니다.
같은 이름의 repository secrets도 사용할 수 있습니다.

| Secret | 값 |
|---|---|
| `ANDROID_KEYSTORE_BASE64` | DGL 업로드 키스토어 파일 전체를 Base64로 인코딩한 문자열 |
| `ANDROID_KEYSTORE_PASSWORD` | 키스토어 비밀번호 |
| `ANDROID_KEY_ALIAS` | 업로드 키의 alias |
| `ANDROID_KEY_PASSWORD` | 해당 키의 비밀번호 |
| `PLAY_SERVICE_ACCOUNT_JSON` | Google Play API 서비스 계정 JSON 키 전체 원문(Base64 아님) |

Windows에서 키스토어 Base64를 클립보드에 복사하는 예:

```powershell
[Convert]::ToBase64String([IO.File]::ReadAllBytes('C:\path\dgl-upload.jks')) | Set-Clipboard
```

Google Play Console에 DGL 앱과 첫 AAB를 먼저 등록하고 Play App Signing의 업로드 키를 맞춥니다.
서비스 계정에는 이 앱의 테스트 트랙 출시 권한을 부여하고 Google Play Developer API를 활성화합니다.
기존 Play Console에 등록된 업로드 키스토어를 사용하며, 매 배포 전 workspace 버전을 올려 커밋합니다.
자동 계산되는 `versionCode`가 이전 업로드보다 커야 합니다. 서비스 계정 설정은 [공식 API 안내](https://developers.google.com/android-publisher/getting_started)를 따릅니다.

로컬 서명 빌드는 `RELEASE_STORE_FILE`, `RELEASE_STORE_PASSWORD`, `RELEASE_KEY_ALIAS`,
`RELEASE_KEY_PASSWORD` 네 환경변수를 모두 설정하고 `./gradlew :androidApp:bundleRelease`를 실행합니다.
결과는 `androidApp/build/outputs/bundle/release/androidApp-release.aab`입니다. 일부 변수만 설정하면
구성 오류로 중단합니다. CI는 서명 AAB를 30일간 artifact로 보관하며 키스토어는 보관하지 않습니다.

### 앱 버전 관리

앱 버전은 `major.minor.patch.revision`입니다. 루트 [Cargo.toml](../Cargo.toml)의 `[workspace.package].version`에
마지막 자리를 SemVer 빌드 메타데이터로 기록합니다. [바이브 실행기](#바이브-실행기와-클라이언트)는 별도 버전을 씁니다. 예를 들어 `1.2.3+45`는 앱에서 `1.2.3.45`로 표시합니다.

- 디버그와 릴리스 모두 새 빌드마다 직전 revision에 1을 더합니다. 상위 자리가 바뀌어도 revision을 유지하며 증가시킵니다.
- 릴리스마다 patch에 1을 더합니다. major와 minor는 명시적 요청이 있을 때만 올립니다.
  major를 올리면 minor와 patch를, minor를 올리면 patch를 0으로 둡니다.
- 빌드 전에 버전을 정하고 `Cargo.lock`도 함께 갱신합니다. 같은 빌드의 모든 플랫폼 패키지는 동일한 버전을 사용합니다.

버전 코드는 `((major × 100 + minor) × 100 + patch) × 100000 + revision`입니다.
앞 세 자리는 각각 0–99, revision은 0–99999입니다. `1.2.3.45`의 코드는 `1020300045`입니다.
[Google Play의 versionCode 범위](https://developer.android.com/studio/publish/versioning)는 1–2100000000입니다.
허용 범위를 벗어나면 빌드를 중단하고 값을 확인합니다.

데스크톱은 창 제목과 앱 정보에 네 자리를 표시하고 `build.json`에 버전과 코드를 기록합니다.
[macOS 번들](https://developer.apple.com/library/archive/documentation/General/Reference/InfoPlistKeyReference/Articles/CoreFoundationKeys.html)은
`CFBundleShortVersionString`에 앞 세 자리, `CFBundleVersion`에 revision을 사용합니다.
[Windows MSIX](WINDOWS.md#2-빌드와-산출물)는 Store 전용 버전으로 변환합니다.
Gradle은 네 자리 버전을 Android `versionName`과 `app/build/generated/appVersion/`의 Kotlin `APP_VERSION`으로 생성합니다.
생성 디렉터리는 Git에 추가하지 않습니다.

빌드한 플랫폼만 골라 검사합니다. GitHub Release는 데스크톱 전용이고 APK·AAB는 별도 Android 릴리스에서 빌드합니다.

```sh
python3 scripts/verify_app_versions.py --mac
python3 scripts/verify_app_versions.py --windows
python3 scripts/verify_app_versions.py --linux
python3 scripts/verify_app_versions.py --android
```

플랫폼을 생략하면 생성 Kotlin·Cargo 메타데이터·원본 Debug APK 버전을 비교합니다. `--android`·`--mac`·
`--windows`·`--linux`를 조합해 필요한 플랫폼만 검사할 수 있습니다. macOS는 실제 `.app`과 메타데이터,
Windows는 ZIP 내부·외부 메타데이터와 MSIX가 있으면 그 매니페스트 버전을 비교하며 Android 도구가 필요하지 않습니다. 실제 네이티브 실행 검증은 별도입니다.
버전을 변경할 때는 [영어](../README.md)·[한국어](../README.ko.md)·[일본어](../README.ja.md) README의 버전과 릴리스 링크를 확인합니다.
Git에서 제외한 `.dashboard-props.json`의 프로젝트·파일별 버전 및 빌드 번호도 별도로 대조합니다.

## 데스크톱 패키징

```sh
python3 scripts/package_rust_mac.py
# release 프로필이 필요할 때
python3 scripts/package_rust_mac.py --release
```

출력은 `artifacts/rust-candidate/mac/DaGaLi.app`과 `build.json`입니다.
스크립트는 Xcode 경로를 설정하고 로컬 ad-hoc 서명·검증을 수행합니다. Developer ID·공증은 하지 않습니다.
저장된 `desktop/resources/dgl.icns`를 번들 Resources에 넣고 `CFBundleIconFile`로 연결한 뒤 서명합니다.
Linux는 `python3 scripts/package_rust_linux.py`로 Ubuntu 24.04 x86_64에서 Release DEB와 AppImage를 만듭니다.
수동 Linux CI·도구 고정·FUSE 없는 실행은 [LINUX.md](LINUX.md)를 따릅니다.
Windows는 `scripts/run_windows.cmd` 또는 `scripts/build_windows.ps1`로 빌드·포터블 ZIP을 생성합니다.
기본은 빌드·ZIP만, `-CheckOnly`는 필수 도구 점검만, `-Test`는 단위 검사, `-Run`은 빌드 후 앱 실행,
`-Msix`는 후속 Store 제출용 MSIX 추가 생성입니다.

### 앱 아이콘 갱신

공통 도형·디자인 명세·크기별 미리보기와 변환 절차는 [앱 아이콘 안내](../assets/app-icon/README.md)에 있습니다.
일반 빌드는 저장된 리소스를 사용합니다. 갱신할 때만 Python 가상환경에 Pillow 11.3.0을 설치하고
`scripts/generate_app_icons.py`로 플랫폼별 리소스를 생성합니다. `--check`로 파일 일치를 확인한 뒤
Android Debug·lint와 macOS 패키징을 확인합니다. Windows는 기존 SDK `rc.exe`로
실행 파일의 아이콘 ID `1`을 컴파일하며 네이티브 빌드·GUI 확인은 Windows에서 별도로 수행합니다.

## 선택 검사

격리 SSH 검사는 OpenSSH·임시 키·독립 tmux socket을 사용하며 기존 사용자 서버·키·tmux 설정을 사용하지 않습니다.
tmux 소스 빌드에는 C 컴파일러·make·libevent·ncurses 개발 헤더가 필요합니다(`build_test_tmux.py`는 `3.3a`·`3.7c`).
`integration.py`의 기본 명령은 Rust 엔진의 `ssh_integration` ignore 검사 전체이며 CI `verify_ssh`와 같습니다.
에이전트 관측 검사가 포함되므로 기본 명령은 `--agent-home` 없이 실행하면 실패합니다.
`--agent-home`은 SSH 직접 실행과 로그인 셸, 독립 tmux 서버에 같은 임시 HOME을 지정합니다.
`--tmux-login-path`를 함께 쓰면 일반 셸의 PATH를 비워 로그인 셸을 통한 tmux 검색과 시스템 `ps` 조회를 검사합니다.
모의 훅을 실행하기 전에 SSH와 tmux의 HOME이 모두 임시 폴더인지 확인합니다.
개별 Rust 검사·JVM 참조·Android 실행은 `--command`로 지정합니다. `--command` 이후 인수와
Cargo의 `--` 구분자는 자식 명령에 그대로 전달합니다.

```sh
python3 scripts/build_test_tmux.py 3.7c
python3 scripts/integration.py --agent-home --tmux .tools/tmux-3.7c/tmux-3.7c/tmux
python3 scripts/integration.py --tmux .tools/tmux-3.7c/tmux-3.7c/tmux --command cargo test --locked -p dgl-core --test ssh_integration isolated_auth_management_input_reconnect -- --ignored --exact
python3 scripts/integration.py --tmux .tools/tmux-3.7c/tmux-3.7c/tmux --command cargo test --locked -p dgl-desktop files::open::tests::desktop_sftp_open_round_trip -- --ignored --exact
```

데스크톱 SFTP 검사는 격리 서버에서 원격 PNG 미리보기·확대·닫기, 내장 편집기의 단축키 저장, 원본 변경 감지, 미저장 변경 확인과 목록 복귀를 검사합니다. 외부 앱으로 열 때는 실행 요청 경로만 기록하며, 전송 목록을 비우고 다른 폴더로 이동한 뒤에도 원래 경로에 자동 업로드되는지 확인합니다. 파일 교체 방식의 저장, 전송 목록에서 파일·폴더 다시 열기, SFTP 닫기와 앱 종료 시 사본 정리, 업로드 전 편집본 보존도 검사합니다.

개별 선택 이름은 `isolated_auth_management_input_reconnect`, `workspace_focus_tree_and_independent_connections`,
`hierarchy_titles_all_sessions_without_screen_reset`, `last_focused_client_takes_the_window_size`,
`resume::healthy_resume_and_blackhole_recovery_preserve_work_without_replaying_input`처럼
`crates/dgl-core/tests/ssh_integration*`의 함수 경로를 사용합니다.

JVM 참조 엔진의 SSH 회귀가 필요할 때만 아래처럼 실행하고 `ssh` 모드 검증기로 결과를 대조합니다.

```sh
python3 scripts/integration.py --tmux .tools/tmux-3.7c/tmux-3.7c/tmux --command ./gradlew :app:desktopTest --rerun-tasks
python3 scripts/verify_test_results.py --mode ssh --output artifacts/jvm-ssh-tests.json
```

### Android 계측

전용 에뮬레이터와 명시적인 `ANDROID_SERIAL`을 사용하며 API36 한 대로 짧게 확인합니다. 전체 API matrix로 확장하지 않습니다.
앱·계측 APK를 먼저 빌드합니다. 계측 APK는 `androidApp/build/outputs/apk/androidTest/debug/androidApp-debug-androidTest.apk`입니다.
선택 이름은 `am instrument -e class` 형식(쉼표로 구분한 `kim.jujin.dglc.Class` 또는 `kim.jujin.dglc.Class#method`)입니다.
실행 스크립트(`rust_android_integration.py`·`workspace_android.py`)는 `scripts/verify_android_results.py`로
선택한 이름의 완료·실패·skip을 대조합니다. `am instrument`를 직접 실행한 결과는 이름 목록과 대조되지 않습니다.
Android 테스트 이름을 바꾸면 이 검증기의 명시적 목록도 갱신합니다.

API36 후보 검사는 SSH fixture 안에서 실행합니다. 기본 선택은 `AndroidPlatformTest`·`AndroidAppFlowTest`·
`AndroidVolumeKeyTest`·`AndroidHierarchyTest`·`AndroidMobileInputTest`이며,
`DGL_ANDROID_TEST_CLASSES`로 바꿀 수 있습니다(예: `kim.jujin.dglc.AndroidConnectionLifetimeTest`,
`kim.jujin.dglc.AndroidOutputRecoveryTest#tabRebindAndWindowSwitchWaitForFreshVisiblePanes`).
`AndroidAppFlowTest`·`AndroidConnectionLifetimeTest`·`AndroidOutputRecoveryTest`는 `dgl.fixture` 인수가 없으면 skip되며
검증기는 이를 실패로 판정하므로 이 경로로만 실행합니다. 결과는 `artifacts/rust-candidate/android/`에 남습니다.

알림 권한 회수는 전용 에뮬레이터에서 `DGL_ANDROID_TEST_CLASSES=kim.jujin.dglc.AgentNotificationTest`로 선택합니다.
`android_integration.py`와 `rust_android_integration.py`는 해당 검사가 포함되면 앱 실행 전에 adb로 알림 권한을
회수하고 알림 검사를 별도 프로세스에서 먼저 실행합니다. 실제 거부 상태와 재허용 후 알림 클릭을 확인하고,
선택한 검사들이 끝나면 시작 시 허용 여부를 복원합니다. 각 프로세스와 전체 선택 목록에서 누락·중복·skip을 검사합니다.
IDE나 `am instrument`로 직접 시작할 때 이미 권한이 있으면 앱의 거부 분기만 모의하므로 실제 권한 회수 확인에는 위 스크립트를 사용합니다.

```sh
./gradlew :androidApp:assembleDebug :androidApp:assembleDebugAndroidTest
ANDROID_SERIAL=emulator-5554 python3 scripts/integration.py --command python3 scripts/rust_android_integration.py
```

작업 공간·모바일 입력·볼륨키·계층은 `workspace_android.py`로 검사합니다. `ANDROID_SERIAL`이 `emulator-`로 시작하는 API36이어야 하며,
화면 크기·밀도·IME·글꼴·애니메이션 설정은 `finally`에서 복원합니다. 결과는 `artifacts/android-workspace/`에 남습니다.
`--section workspace`, `--section mobile-input`, `--section compact`로 필요한 구간만 실행할 수 있습니다.
별도 옵션 `--section mobile-capture`는 `AndroidMobileInputTest`와 `AndroidPlatformTest`를 실행하고, 테스트가 생성한 화면 캡처(실패 화면 포함)를 같은 결과 디렉터리에 수집합니다.

```sh
./gradlew :androidApp:assembleDebug :androidApp:assembleDebugAndroidTest :androidApp:lintDebug
ANDROID_SERIAL=emulator-5554 python3 scripts/workspace_android.py
```

fixture가 필요 없는 메서드는 APK 설치 후 직접 실행할 수 있습니다. 자주 쓰는 선택:

| 범위 | 선택 |
|---|---|
| 하단 CLI 메뉴 | `AndroidMobileInputTest#cliLauncherKeepsImeAndSurvivesResizeWithoutLeakingInput`, `AndroidVolumeKeyTest#cliLauncherCommandsLayoutDismissalAndTargetChanges` |
| 가로 화면 입력 도구 | `AndroidMobileInputTest#mobileLayoutImeComposerAndSharedPreference` (320×760dp에서 회전), `AndroidMobileInputTest#landscapeInputStaysAboveImeWithExpandedPaneTools` (800×411dp, IME 위 도구·포커스·이동 모드 격자) |
| 키보드 항상 보이기 | `AndroidMobileInputTest#alwaysVisibleKeyboardRespectsEditorsLifecycleAndActiveTerminal` |
| 터미널 너비·터치 스크롤 | `AndroidPlatformTest#bundledRendererRemoteColumnsAndTouchScrolling`, `AndroidPlatformTest#windowPanesKeepIndependentScreensAndOnlyTheContainerRequestsSize` |
| IME 프레임 시간 | `AndroidMobileInputTest#imeTransitionsRecordFrameDurations` (결과 `cache/ime-frames.json`) |

```sh
adb -s "$ANDROID_SERIAL" shell am instrument -w -r -e class kim.jujin.dglc.AndroidMobileInputTest#imeTransitionsRecordFrameDurations kim.jujin.dglc.test/androidx.test.runner.AndroidJUnitRunner
adb -s "$ANDROID_SERIAL" shell run-as kim.jujin.dglc cat cache/ime-frames.json
```

IME 프레임 결과는 앱 창의 처리 시간 진단이며 SurfaceFlinger 표시 지연·전체 성능 인수로 해석하지 않습니다.
로그 태그 `DglPresentationTest`의 `elapsedMs`는 요청부터 복원 완료 콜백까지이며 첫 표시 프레임 측정값이 아닙니다.
Debug 빌드의 복귀·구독/연결 세대·화면 ACK·입력 허용 진단은 `adb -s "$ANDROID_SERIAL" logcat -s DglResume`으로 확인합니다.
에뮬레이터 결과는 삼성 키보드 실기·물리 기기의 장시간 잠금/Doze 확인을 대신하지 않습니다.

성능·자원 측정은 [PERFORMANCE.md](PERFORMANCE.md)의 표본·종료 조건을 먼저 정합니다.
에이전트 실제 CLI 검사에는 설치·로그인과 경우에 따라 유료 호출이 필요하므로 [AGENT_STATUS.md](AGENT_STATUS.md)의 범위를 따릅니다.

## 의존성·배포 검사

```sh
./gradlew writeDependencyInventory
python3 scripts/audit_dependencies.py
python3 scripts/verify_licenses.py
python3 scripts/verify_lint.py
python3 scripts/collect_artifacts.py
python3 scripts/scan_secrets.py
```

`audit_dependencies.py`는 Gradle inventory·npm lock과 함께 Cargo.lock의 crates.io 패키지 전체를 OSV에 대조하므로
Rust 툴체인이 필요합니다. runtime은 배포 타깃별(Android 네 ABI의 `dgl-uniffi`, macOS·Windows·Linux의 `dgl-desktop`)
`cargo tree -e normal,no-proc-macro` 결과이며, 나머지는 build/test로 분류합니다. 예외는 `security/dependency-exceptions.json`입니다.
감사 실패도 `artifacts/dependency-audit.json`에 기록합니다. OSV 통신 오류나 inventory 생성 실패를 건너뛰지 않으며,
미검토 알림·기한이 지난 예외는 CI를 실패시킵니다. Android 계측 호스트의 도구 구성도 inventory에 포함됩니다.
잠금 파일이 바뀌면 `writeDependencyInventory`를 다시 실행해 입력 해시를 맞춥니다. Rust 예외는 해당 패키지를 실제로 포함하는 타깃별로 대조합니다.
[보안 모델](SECURITY.md#의존성라이선스lint)에서 예외의 범위와 재검토 조건을 확인합니다.
`collect_artifacts.py`는 빌드된 Debug·Release APK를 확인하고 `artifacts/build-manifest.json`, `artifacts/SHA256SUMS`를 생성합니다.
해시 목록의 APK 경로는 저장소 루트 기준이며, 루트에서 `sha256sum -c artifacts/SHA256SUMS`로 확인합니다.
`collect_rust_android.py`는 원본 Debug APK의 서명·Rust payload를 확인하고
`artifacts/rust-candidate/android/build.json`에 기록합니다. 두 도구 모두 APK를 복사하지 않습니다.
`scan_secrets.py`는 Gitleaks가 필요합니다. 잠금·검증 메타데이터·라이선스 갱신은 생성 결과를 검토하고 반영합니다.

## CI

모든 GitHub Actions는 수동 실행(`workflow_dispatch`)만 사용합니다.
**Build and verify**는 수동 실행 시 Linux 기본 job 하나를 실행합니다.
Python·Rust 코어/UniFFI·web·JVM 단위 검사, Android Debug 빌드·lint, 원문·Wrapper·번역·UI 아이콘·비밀정보·번들 검사를 포함합니다.
GPUI 데스크톱(`dgl-desktop`) 검사는 위 macOS 로컬 명령, Windows는 `build_windows.ps1 -Test`로 별도 실행합니다.
Debug APK는 `android-debug` artifact로 수집합니다.

| 수동 입력 | 추가 작업 |
|---|---|
| `verify_packaging` | Release·계측 APK, Gradle·Cargo·npm 의존성 감사, 라이선스·배포 검사 |
| `verify_ssh` | Rust 엔진 SSH/tmux 3.3a·3.7c 통합 검사, 로그를 artifact로 수집 |
| `verify_android` | Android API 35·36 계측 |

입력은 기본 꺼짐입니다. **Build Windows Rust candidate**는 별도 수동 workflow이며
Windows MSVC 빌드·ZIP만 수행합니다(`msix` 입력을 켜면 미서명 MSIX 추가).
**Build Linux Rust candidate**는 Ubuntu 24.04에서 단위·격리 Local 검사와 DEB·AppImage 생성·추출 검사를 수행합니다. Ubuntu 26.04 컨테이너에서 DEB 설치와 두 실행 파일·Mesa 드라이버의 동적 링크도 확인합니다.
CI 성공은 서명·공개 릴리스·Windows/Linux 실기 인수 완료를 뜻하지 않습니다.

**Dependency security audit**는 별도 수동 workflow입니다.
기존 고정 Java·Rust·Node·Android 도구 환경으로 Gradle inventory와
Rust·Maven·npm OSV 감사를 수행하고 보고서를 14일 보관합니다. APK 빌드·패키징·실기 검사는 포함하지 않습니다.

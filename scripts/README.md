# 스크립트 안내

저장소 루트에서 실행합니다. 일반 Python 도구는 3.9 이상을 사용하며 필수 SDK·JDK·Rust 설정은
[개발 안내](../docs/DEVELOPMENT.md), Windows 도구는 [Windows 안내](../docs/WINDOWS.md)를 따릅니다.
기본 검사에 에뮬레이터·장시간 성능 측정·실제 CLI 호출을 자동으로 추가하지 않습니다.

## 빌드·패키징

| 도구 | 역할·출력 |
|---|---|
| `build_vibe_runners.py` | [바이브 호스트용 Rust 실행기](../docs/DEVELOPMENT.md#바이브-실행기와-클라이언트) 다섯 개를 `target/vibe-runners/`에 준비. Android·데스크톱 패키저에서 호출 |
| `vibe_runner_version.py` | 앱 버전과 별개인 바이브 실행기 버전(`yymmdd.build`) 검사. 실행기를 바꾼 뒤 `--bump`로 버전과 기록 갱신 |
| `build_rust_android.py` | Windows·macOS·Linux에서 Gradle이 선택한 SDK/NDK로 Rust 네 ABI 빌드·UniFFI 생성 |
| `prune_rust_cache.py` | [Rust 빌드 캐시](../docs/DEVELOPMENT.md#rust-빌드-캐시) 및 종료된 DGL Vibe 사본 정리 미리보기. `--apply`로 적용하고 `--worktrees-only`로 사본만 선택. Android Rust 빌드와 데스크톱 패키징 성공 시 자동 실행 |
| `collect_rust_android.py` | 원본 Debug APK의 ID·SDK·네 ABI·Rust payload·서명 확인, `artifacts/rust-candidate/android/build.json` 기록 |
| `app_version.py` | Cargo의 빌드 메타데이터를 포함한 앱 버전과 11자리 버전 코드, Store MSIX 버전 변환 |
| `verify_app_versions.py` | Cargo 버전과 플랫폼 패키지 대조. 기본은 Android이며 `--android`, `--mac`, `--windows`, `--linux`를 조합할 수 있음 |
| `collect_artifacts.py` | 원본 Android Debug/Release APK 정책·assets·라이선스 검사, `artifacts/` manifest·해시 생성 |
| `package_rust_linux.py` | Ubuntu 24.04 x86_64 DEB·AppImage 생성, 공통 Release 실행 파일·시스템 라이브러리 미포함 검사·고지·SHA-256 |
| `package_rust_mac.py` | GPUI Debug/`--release` 빌드, `.app`·Rust 고지·ad-hoc 서명 |
| `run_windows.cmd` / `windows_menu.ps1` | Windows 빌드·실행·검사 메뉴. 1·3은 빌드와 선택한 테스트 성공 후 기존 DGL을 교체·재실행 |
| `windows_tools.ps1` | Windows 필수 도구 전체 점검·선택적 설치/업데이트 |
| `build_windows.ps1` | Windows MSVC 환경 구성·빌드·ZIP. `-CheckOnly`, `-Test`, `-Run`, `-Msix`(Store MSIX 추가) 지원 |
| `package_rust_windows.py` | x64 PE 검사·고지·해시를 포함한 미서명 ZIP 생성. `--msix`일 때 Store 제출용 MSIX(`makeappx`)도 생성 |
| `collect_rust_notices.py` | 배포 대상(Android 네 ABI·macOS host·Windows MSVC·Linux x86_64)과 내장 바이브 실행기에 필요한 Cargo registry 고지·manifest·의존성 목록 수집, 패키저와 `:coreBindings`에서 사용 |
| `generate_app_icons.py` | 공통 앱 아이콘과 플랫폼별 리소스·미리보기 생성. `--check`로 저장 파일 비교. [아이콘 안내](../assets/app-icon/README.md) |

두 APK 검사 도구는 `androidApp/build/outputs/apk/debug/androidApp-debug.apk` 원본을 사용합니다.
`collect_artifacts.py`는 제품 APK에 이전 JVM 엔진이 들어가는지도 검사하고, `assets/third-party/`의 내용과 배포 대상 라이선스 목록을 대조합니다.

## 기본 검사·유지보수

| 도구 | 용도 |
|---|---|
| `generate_locales.py` | `locales/*.json`과 `crates/dgl-core/locales/*.json`의 UI 문구 검증과 Rust·Kotlin 목록 생성. `--check`로 언어별 키·자리표시자·소스 키 사용·생성 파일 일치 검사 |
| `generate_ui_icons.py` | 공통 SVG에서 Compose 벡터·Rust 포함 목록 생성. `--check`로 SVG 형식·생성물 일치 검사; [UI 아이콘 안내](../assets/ui-icons/README.md) |
| `check_prompt.py` / `verify_wrapper.py` | 원문 요구사항·Gradle bootstrap 무결성 |
| `verify_test_results.py` | JVM의 모든 지정 테스트 결과·예상 skip 검사 (`linux`, JVM 참조 SSH용 `ssh`) |
| `verify_android_results.py` | 계측의 지정 테스트 이름·완료·실패/skip 검사; 실행 도구에서 import |
| `verify_lint.py` | lint 진단·검토 조건·만료 확인 |
| `scan_secrets.py` | Gitleaks로 작업 파일·전체 staged snapshot·Git refs 검사 |
| `audit_dependencies.py` | Gradle 선택 inventory·Cargo.lock(crates.io)·npm lock의 OSV 검사. 통신·입력 오류도 실패 보고서로 기록; 수동 **Dependency security audit** workflow와 `verify_packaging`에서 실행 |
| `verify_licenses.py` | 선택 inventory의 라이선스·원문 해시·고지 확인 |
| `refresh_licenses.py` | 명시적으로 요청할 때 라이선스 근거 갱신; 생성 결과 검토 필요 |
| `verify_dependency_origins.py` | `--baseline <갱신 전 verification-metadata.xml>`과 비교해 추가·변경된 의존성을 원본 저장소에서 다시 받아 해시를 확인하고 `security/artifact-origins.json` 갱신 |
| `evidence.py` | 검사 문맥·안전 경로·해시·보고서 공통 함수 |

```sh
python3 -m unittest discover -s scripts/tests -v
```

JVM·Android 테스트를 추가/삭제하면 `verify_test_results.py` / `verify_android_results.py`의 명시적 목록도 갱신합니다.
`test_evidence.py`가 소스 목록의 누락과 이름·결과 위조를 검사합니다. 결과를 맞추려고 실패·skip을 허용하지 않습니다.

## 선택적 통합 검사

| 도구 | 범위 |
|---|---|
| `build_test_tmux.py` | 3.3a/3.7c를 `.tools/`에 빌드; 사용자 tmux는 변경하지 않음 |
| `integration.py` | 임시 OpenSSH·키·독립 tmux socket 생성/정리. 기본은 Rust `ssh_integration` 전체(`--agent-home` 필요), `--command`로 개별 Rust·JVM 참조·Android 지정 |
| `android_integration.py` | fixture 안에서 APK 빌드·설치·전체 기본 runner 실행·이름별 결과 검증 |
| `benchmark_vibe_runner.py` | macOS·Linux에서 실행 파일 경로를 받아 임시 DB로 시작·질문·홈·대화 조회 시간 측정. 기존 실행기와 비교할 때만 `--legacy <경로>` 사용 |
| `vibe_android_smoke.py` | [바이브 화면 검사](../docs/DEVELOPMENT.md#바이브-실행기와-클라이언트). 전용 API 36 AVD에서 `--width`로 320·390(기본)·720·900·1240dp 중 하나를 골라 샘플·격리 SSH, IME·터치 영역, 파일 저장과 프로젝트 터미널 확인. `--sample-only --theme light|dark`는 메모리 표본으로 IDE 배치만 검사합니다. `--handoff`는 390dp에서 GPUI 종료 뒤 모의 CLI의 질문·권한·결과가 한 번씩 반영되는지 확인 |
| `rust_android_integration.py` | 빌드된 APK의 API36 후보 검사·화면 수집. 명시적 이름 목록과 대조하며 fixture 안에서 실행 |
| `workspace_android.py` | 전용 API36 작업 공간·모바일 입력·볼륨키·계층 검사. 기본 구간은 `workspace`, `mobile-input`, `compact`. `--section mobile-capture`는 모바일 입력·플랫폼 검사를 실행하고 생성된 화면을 `artifacts/android-workspace/`에 수집 |
| `android_device.py` | Android 계측 도구의 adb 경로·APK 목록·fixture 전달·설정 복원·화면 수집과 [알림 권한 검사 분리](../docs/DEVELOPMENT.md#android-계측) |
| `verify_android_matrix.py` | API 35·36 전용 AVD에서 전체 계측 실행. `--apis 36`처럼 지정한 API만 실행 가능 |
| `verify_agent_cli.py` | 격리된 환경에서 실제 Claude/Codex 훅 검사; 설치·인증·호출 범위 확인 필요 |

`rust_android_integration.py`의 `DGL_ANDROID_TEST_CLASSES`는 패키지를 포함한 클래스 이름 또는 `Class#method`를 쉼표로 받습니다.
실행 예와 SSH fixture가 필요한 테스트는 [Android 계측 안내](../docs/DEVELOPMENT.md#android-계측)를 따릅니다.

## 선택적 성능·자원 도구

| 도구 | 역할 |
|---|---|
| `migration_performance.py` | Mac CPU/RSS·패키지 크기 수집, 성능 계약 판정. Android 상대 비교는 기준 앱 제거로 판정하지 않음 |
| `migration_android_presentation.py` | API36 Perfetto 표시 trace 수집·상한/첫 표시 분석 |
| `migration_first_presentation.py` | 첫 표시 진단의 Chromium 이벤트·시계·프레임 연결 분석. `migration_android_presentation.py`에서 호출 |
| `verify_resources.py` | Android API35–36 격리 자원 부하 실행·보고서 수집. SSHJ 참조 엔진으로 WebView 터미널을 구동 |
| `resource_workload.py` / `resource_results.py` | 부하 시나리오·표본 판정 공통 코드 |

[성능 계약](../docs/PERFORMANCE.md)에 측정 정의·표본·한계가 있습니다.
`collected`, smoke 통과, xterm 콜백 시각을 전체 성능·표시 지연 합격으로 기록하지 않습니다.

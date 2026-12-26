# 검증 범위와 한계

기본 검증은 기능 검사·유닛 테스트입니다. 명령은 [DEVELOPMENT.md](DEVELOPMENT.md), 남은 작업은 [TASKS.md](../TASKS.md)를 따릅니다.
이 문서는 현재 범위와 알려진 한계만 다룹니다. 변경별 실행 결과는 [HISTORY.md](HISTORY.md)에 요약하고 상세는 Git 이력에서 찾습니다.
실행하지 않았거나 skip·ignore된 검사를 통과로 기록하지 않습니다.

## 기본 검증

| 영역 | 내용 | 예상 제외 |
|---|---|---|
| 원문·도구 | `check_prompt.py`·`verify_wrapper.py`, 번역·UI 아이콘 생성물 `--check`, `scripts/tests` 단위 검사 | Claude CLI·TypeScript를 실행할 수 있는 Node가 필요한 mod 검사만 도구가 없을 때 skip |
| Rust | `cargo test --locked -p dgl-core -p dgl-uniffi`. 공통 계약 fixture 포함. 데스크톱 변경은 macOS에서 `dgl-desktop`까지 | `ssh_integration`·`local_integration`·`desktop_sftp_open_round_trip`과 대화형 macOS Keychain 왕복은 기본 ignore |
| JVM | `:app:desktopTest` 후 `verify_test_results.py --mode linux`로 명시적 이름 목록 대조 | 외부 SSH가 필요한 `IntegrationTest`·`RecoveryTest`·`PerformanceTest`만 예상 skip |
| 웹 | `npm test --prefix web`(Android 터미널 assets) | 없음 |
| Android 빌드 | CI 기본 job의 Debug APK·`lintDebug`와 `verify_lint.py` 검토 목록 대조 | 계측 실행은 선택 |

Android Debug APK는 `androidApp/build/outputs/apk/debug/androidApp-debug.apk` 원본만 검증하며 복사본을 만들지 않습니다.
수동 실행(`workflow_dispatch`)하는 **Build and verify** 기본 job이 위 검사를 실행합니다. GPUI 데스크톱 검사는 macOS 로컬,
Windows는 `build_windows.ps1 -Test`로 별도 실행합니다.

데스크톱 SFTP 회귀 검사는 GPUI에서 탭의 터미널과 파일 화면 전환, 분할 그룹의 상태 유지, 행 선택·폴더 이동, 전송 중 닫기, 파일 더블 클릭과 용량 한도 설정을 다룹니다.
Rust의 로컬 SFTP fixture는 일반 파일 왕복, 승인한 크기 변경 시 중단, 폴더·링크가 섞인 요청의 쓰기 전 거절, Finder 파일 약속의 일괄 검사와 덮어쓰기·취소·재시도를 확인합니다.
내장 편집기는 공통 코어에서 UTF-8 형식 보존과 원본 변경 감지를, GPUI와 JVM에서 각각 들여쓰기, 찾기·바꾸기와 실행 취소를 검사합니다.
네이티브 파일 관리자 드래그와 Android 시스템 선택기는 [기능 인수](../TASKS.md#기능-인수)에 남아 있습니다.

## 기본 범위 밖

| 항목 | 실행 조건 |
|---|---|
| 격리 SSH/tmux 통합 | `scripts/integration.py`로 Rust `ssh_integration` ignore 검사 실행. 에이전트 관측은 `--agent-home` 필수. CI 수동 `verify_ssh`(tmux 3.3a·3.7c) |
| 데스크톱 SFTP 통합 | [격리 OpenSSH 검사](DEVELOPMENT.md#선택-검사)에서 내장 편집기 저장과 충돌 처리, 닫기 확인, 여러 파일의 개별 저장 완료와 덮어쓰기 대기, 파일별 열기·폴더 열기 경로, 임시 사본의 보관과 정리를 확인 |
| JVM 참조 엔진 SSH 회귀 | `integration.py --command ./gradlew :app:desktopTest --rerun-tasks` 후 `verify_test_results.py --mode ssh` |
| Android 계측 | 전용 에뮬레이터·명시적 `ANDROID_SERIAL`에서 필요한 `Class#method`만 선택. `verify_android_results.py`는 skip을 허용하지 않음. 전체 API 35·36은 CI 수동 `verify_android` |
| 바이브 인계 | [GPUI → API 36](DEVELOPMENT.md#데스크톱에서-android로-질문-인계)의 모의 CLI·격리 SSH로 프로세스 종료 후 같은 작업의 답변·권한·결과를 대조. 실계정과 Android 물리 기기는 별도 인수 |
| 배포 검사 | Release·계측 APK, Gradle·Cargo·npm 의존성 감사, 라이선스·산출물 검사. CI 수동 `verify_packaging` |
| 성능·자원 | [PERFORMANCE.md](PERFORMANCE.md)의 표본·종료 조건을 먼저 정한 뒤 실행. 계측 코드·의존성은 계측 APK(androidTest)에만 포함 |
| 실제 CLI 훅 | 설치·로그인·유료 호출이 필요할 수 있어 [AGENT_STATUS.md](AGENT_STATUS.md) 범위를 따름 |

전체 Android API matrix·장시간 반복 계측은 기본 작업에 자동으로 추가하지 않습니다.
CI 성공은 서명·공개 릴리스·실기 인수 완료를 뜻하지 않습니다.

## 결과 해석

- CLI의 버전 출력·비로그인 초기화, 실제 훅 신뢰·모델 실행, 업데이트 전후 결과를 구분합니다. 패키지 관리자에 표시된 버전만으로 실행 성공을 판정하지 않습니다. GPUI AccessKit 및 Android 접근성 노드 검사는 VoiceOver·TalkBack의 음성 낭독을 검증하지 않습니다.
- psmux fixture는 세션 범위·캡처·출력 순서를 검사합니다. Windows 네이티브 빌드·ConPTY·DPAPI·알림·GUI는 사용자가 별도로 확인합니다. Linux CI는 Ubuntu 24.04에서 네이티브 빌드·격리 Local 및 DEB·AppImage 생성·추출을 검사하고, Ubuntu 26.04 컨테이너에서 설치·라이브러리 연결을 확인합니다. [Windows 실기](WINDOWS.md#5-사용자가-windows에서-실행할-검사) · [Linux 실기](LINUX.md)
- Android 성능 하네스(`ResourceScenario`·`ResourceInstrumentation`·`MigrationPresentationProbe`)는 제품 WebView를 SSHJ 참조 엔진으로 구동합니다. CPU·메모리 측정과 표시 프레임의 판정 범위는 [성능 계약](PERFORMANCE.md)에 있습니다.
- tmux 캡처로 복원하는 화면 상태와 로컬에서 유지하는 스크롤·선택은 [창 동기화](TMUX_WINDOW_SYNC.md)와 [복원 ADR](decisions/002-terminal-restoration.md)을 따릅니다.
- 실제 CLI 수신 기록은 [이력](HISTORY.md#에이전트-훅과-상태-관측)에 있습니다. 플랫폼별 물리 기기·IME·OS 알림, 에이전트 실계정, 시작 시 권한 상태에 의존하는 Android 알림 검사, 배포 서명·의존성 감사는 [남은 작업](../TASKS.md)에서 추적합니다.

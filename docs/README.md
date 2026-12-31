# 문서 안내

프로젝트 README에서 지원 플랫폼, 배포본, 시작 방법을 확인하세요. [English](../README.md) · [한국어](../README.ko.md) · [日本語](../README.ja.md)

## 앱 사용

| 하려는 일 | 안내 |
|---|---|
| SSH 연결·재접속, tmux 조작, 세션 프리셋 | [사용 안내](USAGE.md), [호스트와 인증](USAGE.md#호스트와-인증) |
| CLI 결과의 스크린샷·문서·소스 위치 확인 | [터미널 링크와 파일 미리보기](USAGE.md#터미널-링크와-파일-미리보기) |
| 원격 폴더 탐색·파일 전송·텍스트 편집 | [SFTP 탐색기](USAGE.md#sftp-파일-전송-experiment) · [내장 편집기](USAGE.md#내장-편집기) |
| 세션 트리·창·pane 표시, 탭 분할·배치 저장 | [tmux 창 동기화](TMUX_WINDOW_SYNC.md), [작업 공간](UX_WORKSPACE.md) |
| 키보드·마우스·모바일 텍스트 작성 | [터미널 입력](TERMINAL_INPUT.md) |
| 설정 공유, 화면 색상·제목 표시줄 변경 | [내보내기 및 파일 동기화](CLOUD_SYNC.md), [앱 스타일](APPEARANCE.md) |
| CLI 실행·에이전트 상태와 알림 | [에이전트 상태](AGENT_STATUS.md) |
| 여러 호스트의 프로젝트, AI 대화·승인, 코드 편집, Git 변경 검토 | [바이브 모드 (experimental)](VIBE.md) |

## 개발과 검증

| 주제 | 안내 |
|---|---|
| 빌드·기본 검사·CI | [개발 안내](DEVELOPMENT.md), [스크립트 목록](../scripts/README.md) |
| 플랫폼별 빌드·패키징 | [Windows MSVC·ZIP·MSIX](WINDOWS.md), [Linux Local·Secret Service·DEB·AppImage](LINUX.md) |
| 프로젝트 구조·코어 인터페이스 | [아키텍처](ARCHITECTURE.md), [코어 API](CORE_API.md), [화면 복원 ADR](decisions/002-terminal-restoration.md) |
| 검사 범위·선택적 성능 계측 | [검증 범위](VALIDATION.md), [성능 계약](PERFORMANCE.md) |
| 보호 저장·의존성·라이선스 | [보안 모델](SECURITY.md), [제3자 고지](../THIRD_PARTY_NOTICES.md) |
| 디자인 원본과 재생성 | [앱 아이콘](../assets/app-icon/README.md), [UI 아이콘](../assets/ui-icons/README.md), [CLI 실행 아이콘](../assets/launcher/README.md) |
| 공통 테스트 데이터 | [코어·표시·성능 fixture](../fixtures/migration/README.md), [에이전트 훅 fixture](../fixtures/agent-hooks/README.md) |

남은 인수·배포 작업은 [TASKS.md](../TASKS.md), 과거 결정과 검증 근거는 [HISTORY.md](HISTORY.md)에서 찾습니다. 현재 운영 기준은 [AGENTS.md](../AGENTS.md)와 후속 사용자 지시를 따르며 [원문 요구사항](../KICKOFF_PROMPT.md)은 체크섬과 함께 보존합니다.

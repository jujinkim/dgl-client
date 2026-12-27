# 보안 모델과 배포 전 확인

현재 Rust 앱의 SSH 신뢰, 기기별 보호 저장, 의존성·고지 검사 범위를 다룹니다.

## 바이브의 저장 범위와 권한

- 설치 확인 후 호스트 계정의 `~/.local/share/dgl-vibe/v1/`에 실행기와 `vibe.sqlite`를 둡니다. Python은 번들 내용을 대조한 뒤 격리 모드로 실행합니다. 통신은 기존 SSH 또는 Local 표준 입출력을 사용하며 DGL 수신 포트를 열지 않습니다.
- 바이브 DB는 사용자 메시지, 모델 결과, 도구 요청과 답변, 제공자 세션 ID를 저장합니다. POSIX에서는 생성 시 umask 077을 사용하며 Windows에서는 계정 폴더 ACL을 따릅니다. DB 자체는 평문입니다. 같은 호스트 계정의 사용자와 프로세스는 내용을 읽고 작업을 승인할 수 있습니다. 신뢰하는 계정과 프로젝트에서만 사용하세요.
- 기기 설정에는 호스트별 최근 프로젝트 ID와 이름을 최대 12개, 모드와 자동 확인 선택을 저장합니다. 이 항목은 설정 내보내기에서 제외합니다. 작업 경로, 대화, 로그, 작성 중인 의견과 미저장 편집본을 기기 설정이나 Android 상태 복원 데이터에 넣지 않습니다. Local에서는 이 기기가 작업 호스트이므로 호스트 DB는 남습니다.
- 홈 자동 확인은 기존 연결과 명시적으로 선택한 호스트만 사용합니다. 저장된 SSH 신뢰와 인증이 필요합니다. 새 실행기, 필수 훅과 CLI 업데이트는 각각 확인해야 합니다.
- 프로젝트 등록용 SSH 폴더 선택기는 요청한 위치에서 해당 호스트 계정이 볼 수 있는 하위 폴더를 한 단계씩 조회합니다. 파일 내용은 읽지 않으며 조회 내역을 바이브 DB에 기록하지 않습니다. 심볼릭 링크를 열면 실제 경로를 표시합니다. 입력란의 경로는 등록할 때만 전송합니다.
- 세션에서 프로젝트를 불러올 때는 사용자가 연결한 tmux 서버에서 활성 pane의 식별 정보와 작업 폴더를 확인합니다. 터미널 출력과 CLI 대화 기록은 가져오지 않습니다. 프로젝트 관리자는 별도 세션에서 실행하며 세션과 탭의 연결 정보는 앱 메모리에만 둡니다.
- `@` 검색은 호스트에 프로젝트 ID와 조회 ID만 전달합니다. 실행기는 파일을 열지 않고 상대 경로 목록을 반환하며 이 조회를 DB에 기록하지 않습니다. 파일 탐색과 참조 목록에서 심볼릭 링크, Windows 재분석 지점, 여러 경로가 공유하는 파일, `.git`과 바이브 관리 폴더를 제외합니다. 검색어·줄 범위·선택 코드와 초안은 직접 전송하기 전까지 앱 메모리에만 둡니다.
- 프로젝트 편집은 일반 파일의 원본 바이트와 파일 식별 정보로 리비전을 계산합니다. 저장·작업 시작·변경 적용은 같은 SQLite 쓰기 잠금으로 직렬화합니다. 경로, 링크, 기존 형식, 리비전과 AI 쓰기 여부를 확인하고 같은 폴더의 임시 파일로 교체합니다. 교체 직후에도 파일 식별 정보와 내용을 대조하며, 다른 파일로 바뀌었으면 저장을 확정하지 않습니다.
- 외부 프로그램은 이 잠금을 따르지 않습니다. 마지막 검사와 파일 교체는 별도 동작이므로 그사이 외부에서 쓴 내용이 덮어써질 수 있습니다. Git의 검사와 적용 사이에도 같은 제약이 있습니다. 호스트 파일 변경과 DB 결과 기록 사이에 연결이나 프로세스가 종료된 경우도 실제 파일과 작업 폴더를 먼저 확인하세요.
- 수동 대화를 수집하지 않습니다. 채팅 본문, 승인 내용, CLI 로그인 정보는 DGL 설정 동기화·내보내기와 진단 로그에 넣지 않습니다. 프롬프트에 비밀을 넣으면 제공자와 호스트 대화 기록에 남을 수 있습니다. 대화 삭제는 제공자의 데이터나 보존된 worktree를 지우지 않습니다.
- 최초 CLI 설치와 인증은 호스트에서 직접 진행합니다. 훅 변경은 계정별 설정 원본과 검사 토큰을 다시 확인합니다. DGL이 신뢰를 대신 승인하지 않습니다.
- 실행기 설치에 동의한 뒤 프로젝트를 열면 설치된 CLI의 연결과 모델 목록을 자동으로 확인할 수 있습니다. 이 과정에서 CLI가 자체 세션을 만들 수 있습니다. DGL은 시험 메시지를 보내거나 훅을 자동으로 변경하지 않습니다. macOS 격리 속성이 확인된 실행 파일은 자동 검사에서 실행하지 않습니다.
- Claude Code와 Grok Build는 사용자 입력을 보내기 전에 시작 훅의 응답을 확인합니다. 이전 공용 도우미는 해당 에이전트의 확인 절차를 지원하는 것으로 검증된 파일만 허용합니다.
- Codex는 연결 확인과 작업 시작 시 `hooks/list`에서 DGL의 필수 이벤트별 명령과 활성화·신뢰 상태를 대조합니다. 첫 `turn/start` 후 `SessionStart`의 응답을 확인합니다.
- AGY는 `session/prompt`를 보낸 뒤 새 대화에서는 `SessionStart`, `session/load`로 복원한 대화에서만 `PreInvocation`의 응답을 확인합니다.
- Codex와 AGY는 해당 작업에 발급한 일회성 값과 에이전트가 일치해야 결과를 반영하거나 질문·권한 요청에 응답합니다. 확인할 수 없으면 중단하고 이미 전달한 입력을 다시 보내지 않습니다.
- 수동 실행기의 환경변수·Bypass·Worktree 선택을 전달하지 않습니다. 계획 승인과 개별 도구 권한은 독립적입니다. 호스트 사용자가 직접 설치한 CLI의 설정, 플러그인, Git 훅과 필터가 실행될 수 있습니다. 경로 계획과 worktree는 OS 수준의 접근 통제를 제공하지 않습니다. 별도 계정·격리가 필요한 작업은 해당 환경에서 실행하세요.
- CLI별로 현재 세션과 요청 ID를 대조합니다. Codex는 스레드·턴과 요청한 작업을 확인하고 추가 권한의 범위를 해당 턴으로 제한합니다. ACP의 영구 허용은 선택하지 않습니다. 지원하지 않는 질문 형식, 모호한 권한 선택지, 알 수 없는 제어 요청에는 권한을 부여하지 않습니다. CLI 진단 출력이나 인증 오류 원문은 사용자에게 전달하지 않습니다.
- 세션 소유권이 불명확하면 재사용이나 삭제를 중단합니다. 작업 결과가 불확실하면 호스트와 기존 변경을 먼저 확인하세요. 재실행은 사용자가 선택해야 합니다. [변경 적용과 복구](VIBE.md)

## 연결·저장 경계

- 최초 SSH 호스트키는 SHA-256 지문을 사용자가 확인합니다. 저장된 지문 불일치는 인증 전에 차단하며 자동 재시도하지 않습니다.
- Android Keystore, macOS Keychain, Windows CURRENT_USER DPAPI, Linux Secret Service로 자격 증명을 보호합니다.
  Windows는 참조별 entropy·해시 파일명·암호문 교체 저장을 사용합니다. Linux는 서비스 부재·잠금을 구분해 표시하고 잠금을 자동 해제하지 않습니다.
  보호 저장 실패 시 평문으로 대체하지 않습니다.
- 비밀번호·개인키·암호는 실행 중 메모리에 존재합니다. 모든 런타임의 메모리 완전 삭제를 보장하지 않습니다.
- 복구 중 입력을 차단하고 실패한 입력을 자동 재전송하지 않습니다. 연결 종료는 tmux 세션 삭제 명령을 보내지 않습니다.
- SSH 채널 열기·초기 요청과 tmux 명령·화면 캡처·일반 셸 쓰기는 각 15초로 제한합니다.
  제한 시간 초과는 네트워크 오류로 연결을 종료하고 복구합니다. 일부 전송 여부가 불명확한 입력도 실패로 완료하며 재전송하지 않습니다.
  터미널의 정상 유휴 시간에는 적용하지 않습니다. 에이전트 관측은 같은 쓰기 경로를 사용하지만 기존 8초 제한과 관측 실패 시 대체 경로를 유지합니다.
- 원격 출력·사용자 입력·자격 증명을 기본 로그로 기록하지 않습니다. 진단과 수집 보고서에 비밀정보를 포함하지 않습니다.

WebView는 고정 HTTPS appassets origin의 번들만 사용합니다. 외부 탐색·네트워크 요청·file/content 접근·
권한 요청·OSC52 clipboard 접근을 차단하며 bridge는 origin·main frame·타입·크기·대상 세대를 검사합니다.
클립보드는 사용자의 복사·붙여넣기 동작에만 사용하며, 붙여넣기는 텍스트 작성과 같은 크기·대상 세대 검사를 거칩니다.
데스크톱은 화면에 표시한 pane의 실시간 출력에 담긴 OSC 52 복사 요청을 1 MiB까지 클립보드에 씁니다. 원격의 클립보드 읽기는 허용하지 않습니다.
사용자가 켠 경우(기본 꺼짐)에만 데스크톱은 바뀐 tmux paste buffer를 1 MiB UTF-8 텍스트까지 클립보드에 씁니다. 버퍼는 tmux 서버 전체에서
공유하므로 같은 서버의 다른 세션·사용자·스크립트가 바꾼 버퍼도 포함합니다. DGL 창이 활성일 때만 쓰고, 버퍼 내용은 기록하지 않습니다.
터미널의 OSC 8과 일반 링크는 주소를 표시하고 사용자가 열기를 선택한 경우에만 http/https·2048자 이하를 native에서 다시 검증해 외부 앱으로 엽니다.
파일 경로는 네이티브 미리보기에서만 사용합니다. SSH 탭은 해당 호스트의 인증과 신뢰 지문을 확인하는 SFTP 연결을 사용하고, Local 탭만 로컬 파일을 읽습니다. 출력의 경로를 셸 명령에 삽입하지 않습니다. 사용자가 선택한 일반 파일만 크기를 제한해 메모리로 읽습니다. Markdown에 포함된 외부 콘텐츠를 가져오거나 스크립트를 실행하지 않습니다. [지원 형식과 한도](USAGE.md#터미널-링크와-파일-미리보기)

파일 동기화와 내보내기는 호스트·설정의 허용 필드만 공유합니다. 비밀번호·개인키·키 암호·credentialRef·
신뢰 지문·매크로·터미널 기록은 제외합니다. 주소·사용자명과 CLI 실행 옵션의 매개변수·환경변수 값은 공유 파일에 평문으로 남습니다. CLI 옵션에 API 키 등 비밀값을 입력하지 마세요.
가져온 호스트의 인증은 로컬에서 다시 등록합니다. [동기화 범위](CLOUD_SYNC.md)를 따릅니다.

## 저장소와 CI

`scripts/scan_secrets.py`는 Gitleaks로 Git 관리 작업 파일·전체 staged snapshot·refs 이력을 검사합니다.
탐지 값은 출력하지 않습니다. 임시 SSH 키·설정·로그·빌드 출력은 Git에서 제외합니다.
GitHub 저장소의 Secret scanning과 Push protection은 모두 활성 상태입니다. 배포 전에
`gh api repos/jujinkim/dgl-client --jq '.security_and_analysis | [.secret_scanning.status, .secret_scanning_push_protection.status]'`로 다시 확인합니다. 값이 누락되면 미확인으로 처리합니다.
CI는 `contents: read`, Action SHA 고정, `persist-credentials: false`를 사용합니다.
`pull_request_target`이나 자동 release 게시는 사용하지 않습니다. 산출물은 지정 APK·검사 보고서,
수동 Windows workflow의 ZIP(선택 시 MSIX)·`build.json`·해시, 수동 Linux workflow의 DEB·AppImage·`build.json`·해시로 제한합니다.
수동 [Play 내부 테스트 게시](../.github/workflows/publish-google-play-internal.yml)는 `main`에서만 `google-play` environment의
서명·서비스 계정 secret으로 AAB를 서명·검증한 뒤 internal track에 올립니다.

Wrapper 배포/JAR checksum, Gradle verification metadata·dependency lock, Cargo.lock, npm lock을 유지합니다.
고정 값을 바꿀 때 출처와 변경 이유를 검토하며 검증 실패를 피하기 위한 자동 재생성은 하지 않습니다.
원문 요구사항은 `check_prompt.py`, Wrapper는 `verify_wrapper.py`로 검사합니다.

## 의존성·라이선스·lint

`writeDependencyInventory`는 Gradle의 실제 선택 버전·artifact 해시·사용 범위와 그래프를 수집합니다.
`audit_dependencies.py`는 이 inventory, `Cargo.lock`의 crates.io 패키지, npm lock을 OSV에 대조합니다.
필수 그래프 누락·오래된 입력·해시 오류·crates.io 외 Cargo 출처·OSV 통신 실패는 실패로 처리합니다.
Rust runtime 범위는 배포 타깃의 실제 빌드 기능으로 링크되는 일반 의존성입니다. runtime 권고 예외는 호환되는 수정판이 없는
이유(`blockedBy`)·근거·완화 조건·정확한 사용 범위를 갖춰야 하며, 모든 예외는 90일 안에 만료되어 재검토됩니다.
과거 검사 결과의 패키지 수·0건 기록을 현재 버전의 결과로 재사용하지 않습니다.

별도 [Dependency security audit](../.github/workflows/security-audit.yml)는 수동 실행(`workflow_dispatch`)만 사용합니다.
Gradle inventory를 새로 생성하고 Rust·Maven·npm을 감사하며 APK 패키징·실기 검사는 수행하지 않습니다.
통신 실패·불완전한 inventory·미검토 알림·재검토 기한 경과/만료 예외는 실패 처리하고 inventory·감사 보고서를 14일 보관합니다.
통신·입력 오류로 끝난 보고서는 `complete: false`, `status: failed`와 실패 원인을 남깁니다.

SSH 엔진은 [russh 0.67.1](https://github.com/Eugeny/russh/releases/tag/v0.67.1)과 `ring`을 사용합니다.
기존 RSA 키와 암호화된 개인키를 읽는 기능을 명시적으로 켜며, 새 키는 Ed25519로 생성합니다.
[기존 RSA 권고](https://rustsec.org/advisories/RUSTSEC-2023-0071.html)의 수정판인 `rsa 0.10.0`을 사용합니다.
키 파싱 검사는 russh 진입점에서 일반 키로 서명한 인증서와 서명자까지 인증서인 중첩 입력을 구분합니다.

Gradle 플러그인·lint·Android 계측 호스트의 클래스 경로는 따로 해석합니다. 계측 도구의
`unified-test-platform-*` 구성은 빌드 호스트의 테스트 범위입니다. 도구에만 필요한
[Guava](https://github.com/advisories/GHSA-xxph-c9ww-hj94)와 [Netty](https://netty.io/news/) 등의 버전 규칙은
앱 실행 의존성에 적용하지 않습니다.

[의존성 예외](../security/dependency-exceptions.json)는 OSV ID·패키지 버전·사용 범위가 모두 일치해야 합니다.
Rust 실행 예외에는 Cargo 타깃을 명시합니다. 예를 들어 Linux의 글꼴·D-Bus 의존성 예외는 Android나 다른 데스크톱에 적용되지 않습니다.
GPUI 0.2.2의 레이아웃·테스트 도구, Linux 접근성·포털과 UniFFI 코드 생성 등 상위 의존성이 바뀌면 수정판과 실제 사용 경로를 다시 확인합니다.
다음 재검토일은 2027-01-10, 만료일은 2027-01-27입니다.

`verify_licenses.py`는 선택 inventory와 `licenses/dependencies.json`의 원문 해시·고지를 대조합니다.
`refresh_licenses.py`는 검토를 위한 유지보수 도구이며 자동 승인 단계가 아닙니다.
Rust 패키징은 `collect_rust_notices.py`로 Cargo registry의 고지·manifest·DEPENDENCIES.json을 수집합니다.
라이선스 텍스트가 없는 항목은 빈 `licenseFiles`로 드러나며 공개 릴리스 감사 완료를 뜻하지 않습니다.
JediTerm·JVM 고지는 참조 테스트의 의존성 자료이며 Rust 앱이 JVM을 배포한다는 의미가 아닙니다.
[제3자 고지](../THIRD_PARTY_NOTICES.md)를 따릅니다.

lint 검토는 `security/lint-reviews.json`에서 진단 ID·메시지 해시·위치·조건·재검토/만료일을 관리합니다.
`verify_lint.py`는 변경·미검토·만료된 진단을 실패 처리합니다. 보고서의 경고마다 파일 경계까지 확인하며 중복 검토를 거부합니다.
가장 이른 재검토일과 만료일은 목록에서 계산합니다. SDK 변경 전에는 [Android 17의 로컬 네트워크 권한](https://developer.android.com/privacy-and-security/local-network-permission)이
LAN의 SSH·SFTP에 미치는 영향을 확인합니다. 라이브러리 업데이트 경고의 검토와 OSV 감사는 독립적으로 수행합니다.

재현 명령은 [개발 안내](DEVELOPMENT.md)에 있습니다. 기본 CI와 수동 배포 검사의 범위는 다르며,
기본 CI 성공을 서명·실기·공개 배포 완료로 해석하지 않습니다.

## 남은 확인

- macOS 실제 Keychain 저장·재기동, Windows DPAPI round trip·다른 사용자 격리·변조/키 손실 검사, Linux Secret Service 실제 저장·잠금 처리.
- Windows ZIP 실행, 실제 기기·IME·OS 알림, 현재 Rust/Gradle/npm 그래프의 배포 전 감사.
- 서명된 실제 전달물의 고지·키/개인 설정/터미널 기록 제외 확인.

Windows 실행 확인은 사용자 담당입니다. [남은 작업](../TASKS.md)과 [Windows 절차](WINDOWS.md)를 따릅니다.

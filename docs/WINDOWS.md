# Windows Rust 데스크톱 빌드·테스트

Windows **빌드 환경은 유지하며 실제 Windows 실행·실기 검증은 사용자가 별도로 수행**한다.
현재 대상은 네이티브 Windows 10/11 x64, Rust GPUI 앱이다. 이전 JVM/MSI/EXE 설치물은 사용하지 않는다.
배포는 설치 없이 실행하는 **미서명 ZIP(포터블)을 우선**한다. 먼저 사용자가 직접 쓰기 위한 형태다.
Microsoft Store 제출용 **MSIX**는 후속이며 `-Msix`로 선택할 때만 만든다. Store는 제출된 MSIX에
무료로 서명하므로 별도 코드 서명 인증서를 두지 않는다. 아래 스크립트와 수동 CI는 빌드와 패키지 생성을
담당한다. Windows 네이티브 빌드·DPAPI 실행·GUI 인수와 MSIX 설치·Store 제출은 미검증이며
[남은 작업](../TASKS.md)에서 관리한다.

하단 `…`의 CLI 실행 메뉴(Claude Code·Codex·AGY·Grok Build)도 공통 GPUI 구현에 포함된다.
아이콘은 실행 파일에 내장되며 ZIP에는 `simple-icons-LICENSE.md`가 함께 포함된다.
앱 아이콘은 `desktop/resources/windows/dgl.ico`의 여러 크기를 Windows 리소스 ID `1`에
포함한다. Windows target에서만 `embed-resource`가 기존 SDK `rc.exe`로 컴파일하고
GPUI의 기존 창·작업 표시줄 아이콘 로더가 사용한다.
원본·변환 절차는 [앱 아이콘 안내](../assets/app-icon/README.md)에 있으며 일반 Windows 빌드에는
Pillow나 이미지 생성·변환 도구가 필요하지 않다. 네이티브 표시 검증은 사용자 확인 범위다.

**설정 → 내보내기 및 동기화**에서는 파일 내보내기·가져오기와 폴더 동기화를 제공한다.
동기화는 Google Drive·iCloud Drive 등의 로컬 동기화 폴더를 하나의 선택 버튼으로 지정해
`dgl-sync.json`을 읽고 쓰는 공통 파일 구현이다. OAuth·클라우드 SDK·추가 빌드 도구는
필요하지 않다. Windows 실제 Drive 폴더 연동은 미검증이며 [사용 방법](CLOUD_SYNC.md)을 따른다.

## Local·Windows OpenSSH와 psmux

Hosts 최상단의 Local은 SSH 인증·DPAPI 없이 현재 사용자의 psmux 기본 세션을 조회합니다.
psmux 3.4 이상이 필요하며 `winget install psmux`를 사용합니다.
[공식 ZIP](https://github.com/psmux/psmux#installation)을 풀고 psmux.exe 디렉터리를 PATH에 추가해도
됩니다. 원격 Windows OpenSSH에서도 접속 계정의 PATH에 있는 psmux.exe를 조회합니다. 로컬과 원격 모두 세션별 ID와 psmux 제어 프로토콜을 사용합니다. 원격에서 psmux를 사용할 수 없으면 일반 SSH 셸을 엽니다. 에이전트 상세 관측에는 해당 호스트에서 실행 가능한 Python 3.9 이상과 PowerShell이 필요합니다.
설치 후 PATH 반영을 위해 DGL을 다시 시작하고 Local의 다시 확인을 누릅니다. 설치는 자동 실행하지 않습니다.

앱 시작 시 세션을 생성하지 않으며 Local에서 세션 선택·생성을 진행합니다. 여러 세션은 서버별로
연결하며 window/pane ID를 세션 범위로 구분합니다. 연결 종료는 psmux control client만 정리합니다.
psmux fixture 검사는 Windows ConPTY·화면 복구·실제 입력 인수를 대신하지 않습니다. Windows에서
외부 psmux 세션 조회→선택→생성/이름 변경/분할/삭제→앱 종료 후 작업 유지→재연결을 짧게 확인하세요.

### 바이브 관리자 인수

Local과 Windows OpenSSH에서 각각 확인합니다. 같은 계정이면 두 번째 검사에 별도 프로젝트 폴더를 씁니다.
Windows·DGL·Python·psmux 버전과 경로별 결과, 경과 시간만 기록하고 사용자명·폴더 경로·대화 내용은 제외하세요.

1. 외부 작업 세션을 하나 유지하고 `psmux list-sessions`에서 기존 세션을 확인합니다. 바이브 실행기를 설치한 뒤 새 프로젝트를 등록합니다.
2. 새 `dgl-vibe-…` 관리 세션이 하나 생기는지, 같은 프로젝트를 다시 열어도 추가 생성되지 않는지 확인합니다. 실행 중인 작업 없이도 등록 직후부터 유휴 종료를 검사할 수 있습니다.
3. 실계정 사용이 허용된 경우에만 대기 중인 질문이나 승인을 남기고 앱을 종료합니다. 15분이 지나도 관리자가 유지되고, 다시 연결해 한 번만 답할 수 있어야 합니다.
4. 등록 직후 또는 마지막 작업 완료 후 대기 항목이 없는 시점부터 15분을 잽니다. 직전과 직후의 목록을 비교해 관리자만 종료되고 외부 작업이 유지되는지 확인합니다. 남은 세션은 강제로 지우지 말고 재현 조건을 기록합니다.

## 1. 빌드 환경 준비

1. Git for Windows, pip를 포함한 Python 3.9 이상(`python.exe`가 PATH에 있어야 함),
   [Rustup](https://www.rust-lang.org/tools/install)을 설치한다. Rust는 MSVC 호스트를 선택한다.
2. Visual Studio 2022 Build Tools에서 **Desktop development with C++**를 설치한다.
   Visual Studio Installer에서 [`desktop/windows.vsconfig`](../desktop/windows.vsconfig)를
   가져오면 x64 MSVC, CMake, Windows 11 SDK 10.0.26100 및 Spectre 라이브러리를 선택할 수 있다.
   Windows SDK의 `rc.exe`와 **`fxc.exe`**가 필요하다. `-Msix`를 쓸 때만 같은 SDK `bin` 폴더의
   `makeappx.exe`도 확인하며, ZIP 빌드는 `makeappx.exe`가 없어도 진행한다.
3. 저장소를 `C:\src\dgl`처럼 짧은 경로에 clone하고 `main`을 사용한다.
   Windows 데스크톱만 빌드할 때 JDK, Android SDK/NDK, Node.js는 필요하지 않다.

스크립트는 Visual Studio 개발 환경을 x64로 초기화하고 Rust **1.98.1**과
`x86_64-pc-windows-msvc` target을 설치한다. Rust의 전역 기본 버전은 변경하지 않는다.
VS·Python·Rustup 자체는 자동 설치하지 않으며 누락된 도구를 명시하고 중단한다.
WSL은 Linux 호스트이므로 이 Windows 패키지 빌드에는 사용하지 않는다.

첫 패키징에서 [바이브 실행기 빌드](DEVELOPMENT.md#바이브-실행기와-클라이언트)가 Rustup으로 부족한 타깃을 추가한다. Windows에서는 pip로 Zig를, `cargo install --locked`로 고정 버전의 cargo-zigbuild를 `.tools/`에 설치한다. Windows 호스트에 전송할 `dgl-vibe.exe`는 GNU x64 타깃으로 교차 빌드하고 데스크톱 앱은 기존 MSVC x64로 빌드한다. `DGL_VIBE_RUNNERS_DIR`에 미리 빌드한 실행기 다섯 개가 있는 디렉터리의 절대 경로를 지정하면 이 추가 설치를 건너뛴다.

빌드 전 도구만 확인하려면 Rust 1.98.1을 설치한 뒤:

```powershell
rustup toolchain install 1.98.1-x86_64-pc-windows-msvc --profile minimal --target x86_64-pc-windows-msvc
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\build_windows.ps1 -CheckOnly
```

`ExecutionPolicy Bypass`는 해당 PowerShell 프로세스에만 적용된다.
도구 구성은 [Zed의 Windows 개발 환경 안내](https://zed.dev/docs/development/windows)를 참고했고,
셰이더 경로는 이 저장소에 고정된 **GPUI 0.2.2의 build.rs**를 기준으로 한다.
현재 Zed의 다른 버전·그래픽 백엔드 요구사항을 그대로 적용하지 않는다.

## 2. 빌드와 산출물

Windows 작업 메뉴를 열려면 저장소 루트에서 다음 짧은 명령을 사용한다.
탐색기에서 `scripts\run_windows.cmd`를 더블클릭해도 된다.
현재 작업 폴더와 관계없이 동작하며 빌드 실패 시 앱을 실행하지 않는다.

```powershell
.\scripts\run_windows.cmd
```

메뉴: 1 빌드·실행, 2 빌드·ZIP만 생성, 3 빌드·테스트·실행,
4 전체 빌드 도구·업데이트 확인, 5 빌드 도구 설치·업데이트, 0 종료.
선택 작업이 실패해도 결과를 표시하고 메뉴로 돌아오므로 더블클릭한 창이 바로 닫히지 않는다.
인수를 붙이면 메뉴 없이 `build_windows.ps1 -Run`에 그 인수를 더해 실행한다. `-Run`을 직접 붙여도 한 번만 전달한다.
예: 빌드·테스트·실행은 `.\scripts\run_windows.cmd -Test`.

메뉴 1·3과 `-Run`은 Cargo의 대상 디렉터리 아래 `dgl-run-build`에 빌드하므로 빌드 중에도 기존 DGL을 사용할 수 있다.
각 빌드 디렉터리에서 처음 성공하면 `dgl-windows-build.json`에 입력과 결과물의 해시를 기록한다.
다음 실행부터 소스·리소스·Cargo 설정·컴파일러와 주요 빌드 환경이 같고 EXE 해시가 일치하면 `cargo build`를 생략한다.
ZIP·요청한 MSIX·해시 목록·빌드 정보까지 일치하면 패키징도 생략한다. 패키지만 손상되면 기존 EXE로 다시 만든다.
`-Test`는 재사용 여부와 관계없이 실행한다. 패키징 또는 재사용 후와 테스트 종료 후에 [오래된 Rust 중간 파일](DEVELOPMENT.md#rust-빌드-캐시)을 정리한다.
패키징과 선택한 테스트가 성공하면 같은 Release EXE 경로에서 실행 중인 DGL에 종료를 요청한다.
창이 없거나 5초 안에 종료되지 않으면 해당 프로세스를 강제 종료한다.
종료 처리 중 프로세스가 이미 사라졌으면 교체를 계속한다. 파일 잠금이 남아 있으면 같은 경로의 프로세스를 다시 확인하면서 최대 15초 동안 교체를 재시도한다.
교체에 성공한 뒤에만 새 DGL을 실행한다. 재시작 동작은 실제 앱을 열지 않고 `powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\tests\test_restart_windows_app.ps1`로 검사할 수 있다.

도구 확인은 Git·Python·Rustup·VS 2022 Build Tools의 WinGet 업데이트 목록,
Rust 업데이트 정보, 로컬 MSVC·CMake·SDK(rc/fxc)·Python 버전·고정 Rust 도구와 target을
모두 확인한다. 하나가 실패해도 독립된 나머지 항목을 확인하고 마지막에 문제를 모아 표시한다.
WinGet의 업데이트 목록에 나타나지 않는 도구도 있으므로 로컬 필수 도구 검사와 함께 판단한다.
필수 도구에 문제가 있으면 전체 검사를 끝낸 뒤 빌드는 시작하지 않는다.

설치·업데이트 선택은 WinGet으로 위 네 패키지를 각각 설치/업데이트 시도한다.
VS에는 `desktop/windows.vsconfig`를 전달하며 Rust는 프로젝트 고정 버전 1.98.1과
MSVC target을 설치한다. 기존 VS에 빠진 구성 요소는 Visual Studio Installer에서
vsconfig를 가져와 추가해야 할 수 있다. 설치 중 관리자 권한 요청이 나올 수 있다.
WinGet이 없으면 Microsoft Store의 App Installer를 설치/업데이트하거나 도구를 수동 설치한다.
설치 실패도 나머지 항목 처리를 막지 않으며 마지막에 전체 로컬 검사를 다시 수행한다.
PATH 반영이나 재부팅이 필요하면 터미널 또는 Windows를 재시작하고 메뉴 4로 재확인한다.
설치는 메뉴 5에서만 수행하며 메뉴 4는 도구를 설치/업데이트하지 않는다.

저장소 루트에서:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\build_windows.ps1
```

기본 동작은 Release 빌드와 ZIP 생성이다. 앱 실행·설치·테스트를 자동 수행하지 않는다.
Store 제출용 MSIX도 만들려면 `-Msix`를 더한다. `-Msix` 없이 빌드하면 이전에 만든 MSIX는 지워
버전이 다른 패키지가 남지 않게 한다.
GPUI 0.2.2는 Release 빌드에서 `fxc.exe`로 HLSL 셰이더를 컴파일해 포함한다.
Debug 실행은 Cargo registry의 셰이더 소스를 참조하므로 전달용 패키지는 Release만 제공한다.
MSVC CRT 정적 링크 플래그는 이 실행 파일 빌드에만 적용한다.

| 산출물 | 경로 |
|---|---|
| 실행 파일 | `target/x86_64-pc-windows-msvc/release/dgl-desktop.exe` |
| 전달용 ZIP | `artifacts/rust-candidate/windows/dgl-rust-windows-x64.zip` |
| Store 제출용 MSIX(`-Msix`일 때만) | `artifacts/rust-candidate/windows/dgl-rust-windows-x64.msix` |
| 빌드 정보 | `artifacts/rust-candidate/windows/build.json` |
| 패키지 SHA-256 | `artifacts/rust-candidate/windows/SHA256SUMS` |

버전은 루트 `Cargo.toml`의 workspace 값에서 상속합니다. 타이틀바·설정의 `앱 정보` 카테고리와
ZIP의 `build.json`에 같은 버전을 사용합니다. 패키지 버전 비교 절차는 [개발 안내](DEVELOPMENT.md#앱-버전-관리)를 따릅니다.

`CARGO_TARGET_DIR`를 지정하면 실행 파일 경로는 Cargo metadata에서 가져온다.
ZIP에는 실행 파일, GPUI 고지, Rust 의존성 라이선스 원문·목록, 내부 파일 해시와
실행 안내가 들어간다. x64 PE 헤더를 검사한 뒤 패키지를 만든다.
**미서명 개발용 후보**이며 MSI 설치 프로그램이나 정식 서명 배포가 아니다.
빌드 성공과 GUI·그래픽 드라이버·보안 저장 검증 성공은 구분한다.

ZIP을 모두 풀고 `dgl-rust-windows-x64\dgl-desktop.exe`를 실행한다.
GPU 경로는 GPUI 0.2.2의 Direct3D 11이다. 설치·실행 성공 여부는 Windows에서 확인한다.

`-Msix`로 만든 MSIX에는 같은 실행 파일과 고지 파일, `AppxManifest.xml`, 로고(`Assets`)가 들어가며 ZIP 전용
`README.txt`·`build.json`·`SHA256SUMS`는 넣지 않는다. 매니페스트 원본은
`desktop/resources/windows/msix/AppxManifest.xml`이고 [Store 버전 규칙](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/app-package-requirements#package-version-numbering)에 맞게
11자리 버전 코드를 왼쪽부터 3·4·4자리로 나눈다. 첫 칸에는 1을 더하고 Store가 예약한 마지막 칸은 0으로 둔다.
예를 들어 앱 `0.5.2.454`의 코드 `00050200454`는 MSIX에서 `1.5020.454.0`이 된다. 로고는 [앱 아이콘 생성기](../assets/app-icon/README.md)가 만든
배율 100 크기 PNG이며 `resources.pri`는 만들지 않는다. 패키저는 MSIX에 서명하지 않으므로
그대로는 설치되지 않는다. Store 제출과 로컬 확인은 [4절](#4-microsoft-store-msix)을 따른다.

## 3. 수동 CI 빌드

변경이 원격 `main`에 반영된 후 GitHub Actions에서
**Build Windows Rust candidate → Run workflow**를 실행한다.
`windows-2022` runner가 같은 PowerShell 스크립트로 빌드하고
`windows-rust-candidate` artifact에 ZIP·빌드 정보·해시를 올린다. 실행 화면의 `msix` 입력을 켜면
`-Msix`로 빌드해 MSIX도 함께 올린다(기본은 꺼짐).
수동 실행 전용이며 Linux 기본 검증(**Build and verify**)과 별개다.
이 workflow는 앱 실행·DPAPI 테스트·GUI 검증을 하지 않는다.

## 4. Microsoft Store MSIX

ZIP 우선 배포 이후의 후속 단계다.

Store 제출 전에 Partner Center에서 앱 이름을 예약하고 **Product identity**의 값으로
`AppxManifest.xml`의 `Identity`의 `Name`·`Publisher`와 `PublisherDisplayName`을 바꾼다.
저장소의 기본값(`kim.jujin.dglc`, `CN=kim.jujin.dglc`)은 로컬 확인용이며 Store 업로드에서 거부된다.
이 값들은 Store 패키지에 공개되는 식별자이며 비밀정보가 아니다. 바꾼 뒤 `-Msix`로 다시 빌드한다.

**Identity 교체 상태: 미완료.** 사용자가 완료했다고 명시적으로 알리기 전까지 미완료로 기록한다.
저장소 값·빌드 결과·Partner Center 화면 추정으로 완료 처리하지 않는다.

Partner Center 제출에는 MSIX를 서명하지 않은 채 올린다. Store가 인증 후 서명해 배포하고
설치·업데이트·제거도 Store가 담당한다. 웹·GitHub에서 MSIX를 직접 배포하려면 유료 코드 서명 인증서가
필요하므로 하지 않는다. 앱이 자격 증명을 다루므로 개인정보처리방침 URL 요구에 대비하고,
`runFullTrust` 제한 기능 사용 사유(SSH·로컬 파일·Windows DPAPI를 쓰는 데스크톱 앱)를 제출 시 적는다.

Windows 설정의 **개발자 모드**에서는 서명 없이 패키지 내용을 등록해 확인할 수 있다.
MSIX를 임의의 폴더에 압축 해제한 뒤(MSIX는 ZIP 형식) 그 폴더에서:

```powershell
Add-AppxPackage -Register .\AppxManifest.xml
```

시작 메뉴의 **DaGaLi**로 실행하고, 확인 후 `Get-AppxPackage kim.jujin.dglc | Remove-AppxPackage`로 제거한다.
Identity를 바꿨다면 바꾼 `Name`으로 찾는다. 이 등록·실행·알림 확인은 사용자 담당이며 미검증이다.

ZIP판과 다른 점:

- 설정·자격 증명: 앱은 같은 `%LOCALAPPDATA%\dgl-rust-candidate-v1` 경로를 쓰지만 Windows가 MSIX의
  AppData 쓰기를 패키지 전용 위치로 돌린다. Store판에서 바꾼 설정은 ZIP판에 보이지 않으며
  앱을 제거하면 함께 삭제된다.
- 알림: 바로가기·`HKCU` 등록 대신 패키지 ID와 매니페스트의 COM 활성화
  CLSID `{AB49D564-B1DF-43AF-899F-F4A25950066B}`를 사용한다([7절](#7-에이전트-알림)).

## 5. 사용자가 Windows에서 실행할 검사

빌드 후 Rust 코어·데스크톱 단위 테스트까지 실행하려면:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\build_windows.ps1 -Test
```

`-Test`는 선택 옵션이다. Windows DPAPI의 저장/읽기/덮어쓰기/삭제,
평문 미저장, 암호문 변조·다른 항목으로 바꿔치기 거부, 저장 실패 처리를 포함한다.
SFTP 검사는 Windows Shell 데이터 객체에서 단일·다중 파일의 한글·공백 경로를 읽는 동작을 포함한다.
실제 SSH/tmux 통합 테스트는 기본 Cargo 검사에서 ignored이며 성공으로 계산하지 않는다.
Android 바인딩 `dgl-uniffi`는 Windows 앱에 포함되지 않으므로 여기서 돌리지 않고 Linux 기본 CI(수동 **Build and verify**)가 검사한다.
격리 서버 통합 테스트는 [개발 안내](DEVELOPMENT.md)의 별도 명령을 따른다.

실기 확인 항목:

- 앱 창 열기·닫기, 배율/폰트, 한글·일본어 IME, 복사·붙여넣기.
- 최초 호스트키 확인, 비밀번호/키 인증, 저장 후 앱 재시작, 키 변경 시 차단.
- 개인키 파일 선택창의 `.ssh`/사용자 폴더 시작 위치, 폴더·확장자 없는 파일·한글/공백 경로와 선택 취소 후 기존 키 유지.
- 파일 없음·권한 거부·128 KiB 초과, 키 형식·암호 오류를 구분하고 수정 후 저장. 인증 방식 전환, 기존 키를 사용한 편집, DPAPI 저장 후 재실행·키 인증. [개인키 가져오기](USAGE.md#데스크톱-개인키-가져오기)
- 밝은/어두운 테마와 작은 창에서 호스트 편집 스크롤·Tab/Shift+Tab·선택·저장 버튼.
- tmux 세션·창·패널 관리, 연결 종료 후 같은 원격 작업으로 복귀, 연결 복구.
- SFTP에서 파일 하나를 끌어 탐색기에 놓기, 앱 안에 다시 놓기, `Esc`로 취소하기. 앱이 종료되지 않고 취소한 파일이 재업로드되지 않는지 확인.
- 탐색기에서 분할 화면의 SFTP 패널로 여러 파일을 놓아 해당 원격 폴더에 업로드되는지 확인. 더블 클릭 확인창과 하단 전송 목록의 **바로 열기**·**폴더 열기**도 확인.
- 다른 Windows 사용자에서 암호문 복호화 거부, 실제 프로필/DPAPI 키 손실 처리.

### 종료와 진단

창의 **X**, `Alt+F4`, `Ctrl+Shift+Q`는 모두 보류 중인 최근 세션과 창 크기를 저장하고 SFTP 전송을 취소한다.
열린 탭과 사이드바의 조회용 연결에 종료를 요청하며 원격 tmux 세션과 로컬 psmux 서버는 유지한다.
연결 정리와 Tokio 런타임 종료의 대기 시간은 모두 합쳐 최대 3초다.

각 종료 방법을 연결이 없을 때, SSH 재접속 중, Local psmux 연결 중, SFTP 전송 중에 확인한다.
종료 요청 후 5초 안에 기존 `dgl-desktop.exe`의 PID가 사라지는지 확인하고, 다시 실행해 창 크기와 기존 작업으로의 복귀를 확인한다.
빌드 스크립트의 `-Run`은 이전 프로세스를 강제 종료할 수 있으므로 이 검사에서는 EXE를 직접 실행한다.

종료가 지연되면 ZIP을 푼 실행 파일 폴더에서 PowerShell로 진단 로그를 켜고 PID를 기록한다.

```powershell
$env:DGL_SHUTDOWN_LOG = '1'
$app = Start-Process -FilePath .\dgl-desktop.exe -PassThru
Remove-Item Env:DGL_SHUTDOWN_LOG
$app.Id
```

창을 닫은 뒤 같은 PowerShell에서 `$app.HasExited`와 설정 폴더의 `shutdown.log`를 확인한다.
기본 경로는 `%LOCALAPPDATA%\dgl-rust-candidate-v1\shutdown.log`이며 `DGL_CANDIDATE_DIR`을 지정하면 그 폴더에 기록한다.
로그는 기본적으로 꺼져 있으며 PID, 종료 시작 후 경과 시간(ms), 단계 이름만 남긴다.
`event_loop_returned`는 GPUI 루프 복귀, `connections_timeout`은 연결 대기 만료, `runtime_returned`는 런타임 종료 호출의 복귀를 뜻한다.

## 6. 저장 영역과 키보드

설정은 `%LOCALAPPDATA%\dgl-rust-candidate-v1\settings.json`, 자격 증명은 같은 폴더의
`credentials\<SHA-256>.sealed`에 저장한다. `DGL_CANDIDATE_DIR`로 둘 다 옮길 수 있다.
기존 JVM 앱 데이터를 자동 이전하거나 덮어쓰지 않는다.

보호는 [현재 사용자 범위 DPAPI](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata)를
사용하며 MACHINE scope와 평문 fallback은 없다. 참조별 entropy로 항목 바꿔치기를 거부한다.

| 동작 | Windows 키 |
|---|---|
| 입력 필드 전체 선택·복사·붙여넣기·잘라내기 | `Ctrl+A/C/V/X` |
| 터미널 복사·붙여넣기 | `Ctrl+Shift+C/V` |
| 원격 인터럽트 | `Ctrl+C` |
| 호스트 추가 / 세션 생성 | `Ctrl+Shift+N` / `Ctrl+Shift+S` |
| 연결 종료 / 연결 전환 | `Ctrl+Shift+W` / `Ctrl+Shift+F1–F9` |
| 새로고침 / 설정 / 앱 종료 | `Ctrl+Shift+R` / `Ctrl+Shift+P` / `Ctrl+Shift+Q` |

이 표 밖의 `Ctrl+Shift` 조합(방향키, `F10`–`F12` 등)은 원격 애플리케이션으로 보낸다.

## 7. 에이전트 알림

탭·패널의 프로세스 식별과 선택적 공식 훅 연동은 [공통 안내](AGENT_STATUS.md)를 따른다.
Windows 알림은 WinRT 네이티브 토스트이며 PowerShell이나 다른 앱의 알림 ID를 사용하지 않는다.
ZIP·MSIX 배포와 기존 빌드 진입점은 유지한다. 추가 빌드 도구는 없으며 `windows` crate의
알림·COM·레지스트리·패키지 API를 사용한다. 실행 중 패키지 ID가 있으면 MSIX, 없으면 ZIP 방식으로 동작한다.

**ZIP판**은 **설정 → 에이전트**에서 **OS 알림**을 켜면 현재 사용자에게 아래 항목을 등록한다. 관리자 권한은 필요하지 않다.
이후 OS 알림이 켜진 앱 시작에도 등록 경로를 갱신하므로 ZIP 폴더를 옮긴 뒤에는 앱을 직접 실행한다.

- AUMID: `kim.jujin.dglc`
- 바로가기: `%APPDATA%\Microsoft\Windows\Start Menu\Programs\DaGaLi.lnk`
- `HKCU\Software\Classes\AppUserModelId\kim.jujin.dglc`
- COM 활성화 CLSID: `{5FD514F1-B83F-4F6D-A85B-156AD0E79E33}`
- `HKCU\Software\Classes\CLSID\{5FD514F1-B83F-4F6D-A85B-156AD0E79E33}\LocalServer32`
  값은 현재 실행 파일과 `--agent-toast` 인자이다.

클릭은 이벤트 ID로 앱의 기존 연결·패널을 찾는다. 앱이 종료되어 최근 이벤트가 없거나 패널이 사라졌으면
연결 종료 안내를 표시하며 자동 재접속·원격 입력·승인을 하지 않는다. OS 알림을 꺼도 기존 사용자
등록은 남는다. 앱을 완전히 제거할 때 위 **dgl 전용** 바로가기와 두 레지스트리 하위 트리만 제거할 수 있다.
사용자 설정·자격 증명과 다른 앱의 등록은 별개다.

**MSIX판**은 위 항목을 쓰지 않는다. AUMID는 패키지(`<PackageFamilyName>!DaGaLi`)가 정하고,
시작 메뉴 항목과 COM 활성화 CLSID `{AB49D564-B1DF-43AF-899F-F4A25950066B}`는 `AppxManifest.xml`에
선언되어 앱 제거 시 함께 사라진다. ZIP판과 CLSID가 달라 한 사용자에게 두 판이 함께 있어도 충돌하지 않는다.
두 CLSID와 `--agent-toast` 인자가 Rust 코드와 매니페스트에서 일치하는지는 패키저 단위 검사가 확인한다.

Mac에서 반복 실행할 수 있는 확인은 패키저 단위 검사(`scripts/tests/test_windows_package.py`)뿐이다.
토스트 어댑터는 dgl-core 대신 간단한 대체 타입을 둔 임시 crate로 Windows GNU 대상 타입 검사를 했으나
저장소의 반복 실행 진입점은 없다. 이는 MSVC 전체 빌드와 Windows에서의 COM 활성화·알림 표시 검증을 대체하지 않으며, 후자는 미검증이다. 사용자 실기 항목:

1. ZIP을 풀어 실행하고 OS 알림을 켠 뒤 Windows 알림 설정에 dgl 자체 이름이 나타나는지 확인한다.
   MSIX는 [4절](#4-microsoft-store-msix)의 개발자 모드 등록으로 같은 항목을 확인한다.
2. 다른 탭·패널 또는 다른 앱을 보는 동안 공식 훅 이벤트를 발생시켜 알림·클릭 이동을 확인한다.
3. 현재 보이는 패널의 알림 생략, 집중 모드/권한 거부 시 앱 내 이벤트 보존을 확인한다.
4. 패널 종료·앱 종료 뒤 기존 토스트 클릭 시 종료 안내와 재접속/입력 미전송을 확인한다.

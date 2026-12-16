# Emerald Core

**소프트웨어를 만드는 사람을 위한 무료 오픈소스 Mac 정리 앱.** Emerald Core는 디스크를 차지하는 것 —
캐시, 빌드 폴더, 오래된 AI 코딩 세션, 중복 파일, 큰 파일 — 을 찾아 항목마다 무엇인지 설명하고, 사용자가 고른
것만 정리합니다. 샌드박스 안에서 실행되고, 검사는 Rust 엔진이 합니다.

> **베타(v0.1.0)입니다.** 저희 Mac에서는 잘 동작하지만 다듬어지지 않은 곳이 있을 수 있습니다. 발견하신 문제를
> 알려 주세요.

[English README](README.md)

## Emerald Core만의 기능

- **AI 작업 공간 정리.** Claude Code, Codex, Cursor, VS Code, Windsurf는 모든 세션을 디스크에 남깁니다.
  Emerald Core는 이를 도구 › 프로젝트 › 세션 순서로 보여 주고, 이미 없어진 프로젝트나 몇 달 동안 쓰지 않은
  프로젝트를 표시하며, 고른 것만 휴지통으로 옮깁니다. 1시간 안에 쓴 세션과 실행 중인 편집기의 작업 공간은 고를 수
  없고, 로그인·설정 파일은 건드리지 않습니다.
- **프로젝트 보안 검사.** 프로젝트 폴더를 고르면 유출된 비밀 값(Gitleaks 규칙), 위험한 코드 패턴, 알려진
  취약점이 있는 의존성을 찾습니다. 찾은 값은 가려서 보여 줍니다. 취약점 조회는 먼저 동의를 받습니다
  ([개인정보](#개인정보) 참고).
- **Rust 검사 엔진.** 검사, 안전 확인, 모든 삭제는 타입이 정해진 경계 뒤의 Rust에서 실행되고, SwiftUI 앱은
  결과를 보여 주고 사용자의 결정을 받기만 합니다.

Emerald Core는 **[Purge](https://github.com/jithin-sabu/purge-app)(Jithin Sabu, MIT)** 를 기반으로
개발자용 기능을 더해 만들었습니다. Jithin에게 감사드립니다. 가져온 코드와 서드파티 라이선스 전체 목록은
[ThirdPartyNotices.txt](emerald-gui/EmeraldCore/Resources/ThirdPartyNotices.txt)에 있습니다.

## 스크린샷

| 라이트 | 다크 |
| --- | --- |
| ![개요](docs/screenshots/overview-light.png) | ![개요, 다크](docs/screenshots/overview-dark.png) |
| ![개발자 정크](docs/screenshots/devjunk-light.png) | ![AI 작업 공간, 다크](docs/screenshots/aiworkspace-dark.png) |
| ![중복 파일](docs/screenshots/duplicates-light.png) | ![프로젝트 보안, 다크](docs/screenshots/projectsecurity-dark.png) |

스크린샷은 지어낸 데모 데이터로 찍었습니다(영어 화면).

## 할 수 있는 일

- **개요** — 디스크 사용량을 한눈에(같은 바이트는 한 번만 셈), 그리고 *정리해도 안전* 항목만 정리하는 버튼 하나.
- **정리** — 시스템 정크(캐시·로그, 앱별 보기 포함), 개발자 정크(Xcode, 패키지 관리자 캐시, 프로젝트 빌드 폴더),
  AI 작업 공간, 손상된 환경설정.
- **검토** — 대용량 및 오래된 파일, 중복 파일, 유사 이미지, 다운로드, 응용 프로그램(앱이 남기는 파일 포함).
- **보호** — 고른 폴더를 검사하는 악성코드 제거(YARA-X 규칙, 되돌릴 수 있는 격리)와 프로젝트 보안.
- **도구** — 저장 공간(폴더별로 어디에 공간이 쓰이는지)과 성능.

## 파일을 안전하게 지키는 방식

- **처음에는 아무것도 선택되어 있지 않습니다.** 모든 목록이 0개 선택으로 시작합니다.
- **먼저 전체 계획을 보여 줍니다.** 확인창에 무엇이 어디로 가는지 나오고, Return 키로는 정리가 실행되지 않습니다.
- **개인 파일은 휴지통으로 갑니다.** 다시 생기는 항목(캐시, 로그, 개발 빌드 결과물)만 바로 삭제하고, 어느 방식인지
  확인창에 적습니다.
- **실행 직전에 다시 확인합니다.** 엔진이 옮기기 바로 전에 항목의 정체와 위치를 다시 확인하고, 검사 뒤에 바뀐 항목은
  건너뜁니다.
- **모든 정리를 기록합니다.** 정리 기록에서 무엇을 지웠는지, 어디로 갔는지, 공간이 얼마나 생겼는지 볼 수 있습니다.

## 개인정보

- 계정, 추적, 분석이 없습니다.
- 네트워크는 두 가지에만, 사용자가 요청할 때만 씁니다.
  - **업데이트 확인**을 누르면(앱 메뉴, 정보 창, 설정 › 정보) GitHub에 최신 릴리스를 묻습니다. 앱 이름과
    버전만 보내고, 사용자나 Mac에 관한 정보는 보내지 않습니다. 자동·백그라운드 확인은 없습니다.
  - 프로젝트 보안의 [OSV.dev](https://osv.dev) 취약점 조회. 사용자가 동의한 뒤에만 씁니다. 의존성마다
    생태계·패키지 이름·버전만 보냅니다(상세를 열면 그 취약점 ID). 파일 경로, 프로젝트 이름, 파일 내용은
    보내지 않습니다.
- 그 밖의 모든 것은 Mac 안에만 있습니다.

## 설치

**Homebrew로**

```sh
brew install --cask AbletonPilot/tap/emerald-core
```

**직접**

1. [Releases](https://github.com/AbletonPilot/emerald-core/releases)에서 `EmeraldCore-0.1.0.dmg`를 받습니다.
   받은 파일을 확인하려면 `EmeraldCore-0.1.0.dmg.sha256`을 같은 폴더에 두고
   `shasum -a 256 -c EmeraldCore-0.1.0.dmg.sha256`을 실행합니다.
2. DMG를 열고 **Emerald Core**를 **응용 프로그램** 폴더로 끌어 놓습니다.

**macOS 14 Sonoma 이상**, Apple 실리콘과 Intel Mac에서 동작합니다.

### 처음 실행: '그래도 열기'

Emerald Core는 무료이고 Apple의 공증을 받지 않았습니다. 그래서 처음 열 때 macOS가 앱을 확인할 수 없다며
막습니다. 한 번만 이렇게 열어 주세요.

1. 응용 프로그램 폴더에서 **Emerald Core**를 엽니다. macOS가 막으면 **완료**를 누릅니다. 강조된 단추가
   '휴지통으로 이동'이니 Return 키는 누르지 마세요.
2. **시스템 설정 › 개인정보 보호 및 보안**을 열고 아래의 **보안**으로 내려갑니다. Emerald Core에 관한 줄 옆의
   **그래도 열기**를 누릅니다. 이 버튼은 1단계 뒤 약 1시간 동안 보입니다.
3. 로그인 암호를 넣고, macOS가 한 번 더 물으면 **열기**를 누릅니다.

macOS 14 Sonoma에서는 응용 프로그램 폴더에서 앱을 Control-클릭하고 **열기**를 고른 뒤 **열기**를 눌러도
됩니다. 업데이트 뒤 다시 물을 수 있고, 방법은 같습니다.

### 업데이트

- 앱에서: **Emerald Core › 업데이트 확인…**(정보 창, 설정 › 정보에도 있음)이 지금 버전과 최신 릴리스를 비교하고,
  새 버전이 있으면 Releases 페이지를 엽니다.
- Homebrew로: `brew upgrade --cask emerald-core`
- 직접: 새 DMG를 받아 응용 프로그램 폴더의 앱을 바꿉니다.

설정, 저장한 폴더, 정리 기록은 그대로 남습니다. 모든 릴리스가 같은 인증서로 서명되므로, 앱에 준 폴더 허용도
macOS가 그대로 기억합니다.

**처음 실행할 때 폴더를 묻는 이유:** Emerald Core는 macOS 앱 샌드박스 안에서 실행되므로 사용자가 고른 폴더만 볼
수 있습니다. 처음에 홈 폴더(또는 검사할 폴더)를 한 번 묻고 그 선택을 기억합니다. 전체 디스크 접근 권한은 필요
없습니다.

## 소스에서 빌드

macOS 14 이상, **Xcode 26**(26.5에서 확인), [rustup](https://rustup.rs)으로 설치한 **Rust**
(`rust-toolchain.toml`에 고정된 stable 툴체인이 자동으로 설치됩니다), 그리고 생성된 Swift 바인딩을
정리하는 **[SwiftFormat 0.64.8](https://github.com/nicklockwood/SwiftFormat/releases/tag/0.64.8)**이
필요합니다. 이 버전을 `PATH` 맨 앞에 두거나 `SWIFTFORMAT`에 그 경로를 지정합니다.

```sh
git clone https://github.com/AbletonPilot/emerald-core.git
cd emerald-core

# Rust 엔진과 Swift 바인딩 (Apple 실리콘, 디버그)
emerald-gui/Scripts/build_rust.sh --debug --arm64 --app-store

# 앱
xcodebuild -project emerald-gui/EmeraldCore.xcodeproj -scheme EmeraldCore \
  -configuration Debug -destination 'platform=macOS,arch=arm64' build
```

Intel Mac에서는 `--x86_64`와 `arch=x86_64`를 씁니다. Debug 빌드에는 아직 개발 중인 도구도 보입니다.

테스트:

```sh
cargo test --lib --no-default-features --features app-store --locked   # 엔진(배포 구성)
cargo test --workspace --locked                                         # 엔진(모든 기능)
xcodebuild test -project emerald-gui/EmeraldCore.xcodeproj -scheme EmeraldCore \
  -destination 'platform=macOS,arch=arm64'                              # Swift 단위 테스트
```

출시 빌드(유니버설, Hardened Runtime)는 `scripts/release.sh`가 만듭니다. 프로젝트의 자체 서명 인증서로 서명한
DMG와 SHA-256 파일이 나오며, 공증은 받지 않습니다. 직접 빌드하려면 키체인 접근에서 코드 서명용 자체 서명 인증서를
만들고 `SIGNING_IDENTITY`와 `SIGNING_CERT_SHA1`을 지정하세요. 프로젝트 구조와 모든 변경이 지키는 규칙은
[CONTRIBUTING.md](CONTRIBUTING.md)를 보세요.

## 문제 신고

[버그 신고 양식](https://github.com/AbletonPilot/emerald-core/issues/new/choose)으로 이슈를 열어 주세요.
경로와 스크린샷에서 사용자 이름과 개인 폴더 이름은 지워 주세요. 보안 문제는 [SECURITY.md](SECURITY.md)를 보세요.

## 라이선스

[MIT](LICENSE) © 2026 Blueberry Bee. 서드파티 코드와 데이터는 각자의 라이선스를 따르며
[ThirdPartyNotices.txt](emerald-gui/EmeraldCore/Resources/ThirdPartyNotices.txt)에 정리되어 있습니다.

이 소프트웨어는 어떠한 보증도 없이 "있는 그대로" 제공됩니다. 사용자가 고른 파일을 지우므로, 잃으면 안 되는 파일은
백업해 두세요.

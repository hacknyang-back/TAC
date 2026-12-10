<p align="center">
  <img src="assets/mascot.png" width="140" alt="HackNyang TAC">
</p>

<h1 align="center">HackNyang TAC</h1>
<p align="center"><b>Terminal Access Center</b> — Windows용 가벼운 SSH/SFTP 데스크톱 클라이언트</p>
<p align="center">Tauri 2 · Rust (russh) · React · xterm.js · SQLite · Windows DPAPI</p>

<p align="center">
  <img src="docs/screenshots/linux-tabs.png" width="860" alt="탭으로 여러 서버에 접속한 화면">
</p>

Xshell·Xftp 없이 TAC 하나로 매일 하는 서버 작업을 하는 것이 목표입니다.
기능 수가 아니라 매일 쓰는 기능의 완성도를 기준으로 만듭니다. 설치 파일은 약 4.7MB입니다.

> **현재 상태: v0.1.0 (개발 중)**
> Windows 11에서 빌드와 첫 실행까지 확인했습니다. 필수 시나리오의 Windows 검증은 아직 진행 전입니다.
> 무엇이 확인됐고 무엇이 안 됐는지는 [`docs/TEST_MATRIX.md`](docs/TEST_MATRIX.md)에 그대로 적어 둡니다.

## 화면

| 화면 분할 | SFTP 파일 전송 |
|---|---|
| ![터미널을 오른쪽·아래로 분할한 화면](docs/screenshots/linux-split.png) | ![로컬과 원격을 나란히 보는 SFTP 화면](docs/screenshots/linux-sftp.png) |
| 한 탭 안에서 오른쪽·아래로 나눠 씁니다 | 터미널의 현재 폴더에서 바로 열립니다 |

| htop · vim · tmux | Windows 11 첫 실행 |
|---|---|
| ![htop 실행 화면](docs/screenshots/linux-htop.png) | ![Windows 11에서 새 세션 대화상자가 열린 화면](docs/windows-first-run.png) |
| 전체 화면 프로그램도 그대로 동작합니다 | 새 세션 등록 대화상자 |

탭·분할·SFTP·htop 화면은 Linux 빌드에서, Windows 11 첫 실행 화면은 Windows 빌드에서 찍었습니다.

## 주요 기능
- **SSH 터미널**: 탭, 화면 분할, 세션 복제, 끊기면 Enter로 다시 연결
- **SFTP**: 로컬·원격 2단 보기, 폴더째 전송, 충돌 시 건너뛰기/덮어쓰기, 취소·재시도
- **인증**: 비밀번호, SSH 키(ed25519, RSA, 암호가 걸린 키)
- **보안**: 비밀번호는 Windows DPAPI로만 저장, 호스트 키가 바뀌면 접속 차단
- **가져오기**: Xshell 세션(.xsh), OpenSSH config
- **하지 않는 것**: 회원가입, 클라우드 계정, 텔레메트리, 로컬 리스닝 포트

## 내려받기
[`release/`](release) 폴더에 Windows 11 x64용 빌드가 있습니다.

| 파일 | 용도 |
|---|---|
| `HackNyang TAC_0.1.0_x64-setup.exe` | 설치 파일. 시작 메뉴와 제거 항목이 생깁니다 |
| `tac.exe` | 설치 없이 바로 실행하는 단일 파일 |

WebView2 Runtime이 필요합니다(Windows 11은 기본 포함). 코드 서명이 없어서 처음 실행할 때 Windows SmartScreen이나 백신 경고가 뜰 수 있습니다.
`main`에 push하면 GitHub Actions가 Windows에서 자동으로 빌드하고, 결과는 Actions 탭의 Artifacts에서 받을 수 있습니다.

## 문서
- 규칙: [`CLAUDE.md`](CLAUDE.md) · 지시문 최종본: [`docs/MASTER_DIRECTIVE.md`](docs/MASTER_DIRECTIVE.md)
- 요구사항: [`docs/REQUIREMENTS.md`](docs/REQUIREMENTS.md) · 테스트 현황: [`docs/TEST_MATRIX.md`](docs/TEST_MATRIX.md) · 결정 기록: [`docs/DECISIONS.md`](docs/DECISIONS.md)

## Windows에서 빌드
준비물: Rust(stable, MSVC), Node.js 22 이상, Visual Studio C++ Build Tools("C++를 사용한 데스크톱 개발"), WebView2 Runtime(Windows 11은 기본 포함).
NASM은 없어도 됩니다(`src-tauri/.cargo/config.toml`에서 미리 어셈블된 오브젝트를 쓰도록 설정).

```powershell
npm install
npm run tauri dev      # 개발 실행
npm run tauri build    # src-tauri\target\release\bundle\nsis\ 에 Setup.exe 생성
```

Portable: `src-tauri\target\release\tac.exe`를 폴더에 복사하고 같은 폴더에 빈 파일 `portable.flag`를 만든다. 데이터는 그 폴더의 `data\`에 저장된다.

## 테스트
```powershell
cd src-tauri
cargo test                                   # 단위 테스트
$env:TAC_E2E=1; cargo test e2e -- --nocapture --test-threads=1   # 실제 SSH 서버 대상 (환경 변수는 src\e2e.rs 참고)
```

## 구조
```
src/                 React UI (App.tsx 탭·분할, terminal.ts 터미널 컨트롤러, SftpView.tsx, Sidebar.tsx)
src-tauri/src/
  ssh.rs             연결·인증·호스트 키·터미널 패널
  sftp.rs            SFTP 파일 관리·전송
  store.rs           SQLite (세션, 그룹, 호스트 키, 설정)
  secret.rs          Windows DPAPI
  import.rs          Xshell .xsh / OpenSSH config 가져오기
  e2e.rs             실제 sshd 대상 테스트
```

## 단축키
| 키 | 동작 |
|---|---|
| Ctrl+Shift+D | 세션 복제 (새 탭) |
| Ctrl+Shift+S | 현재 서버 SFTP |
| Ctrl+Shift+E / O | 오른쪽 / 아래 분할 |
| Ctrl+Shift+C / V | 복사 / 붙여넣기 (Ctrl+Insert / Shift+Insert도 가능) |
| Ctrl+Shift+F | 터미널에서 찾기 |
| Ctrl+Tab, Alt+1~9 | 탭 이동 |
| Ctrl+Shift+W | 탭 닫기 |
| Ctrl+Shift+R | 다시 연결 (끊긴 탭에서는 Enter) |
| Ctrl+Shift+N / L / B | 새 세션 / 빠른 연결 / 세션 목록 숨기기 |
| Ctrl+마우스 휠 | 글자 크기 |

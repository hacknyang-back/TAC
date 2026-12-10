# HackNyang TAC — Terminal Access Center

Windows용 가벼운 SSH/SFTP 데스크톱 클라이언트. Tauri 2 + Rust(russh) + React + xterm.js.

- 규칙: `CLAUDE.md` · 지시문 최종본: `docs/MASTER_DIRECTIVE.md`
- 요구사항: `docs/REQUIREMENTS.md` · 테스트 현황: `docs/TEST_MATRIX.md` · 결정 기록: `docs/DECISIONS.md`

## Windows에서 빌드
준비물: Rust(stable, MSVC), Node.js 22 이상, Visual Studio C++ Build Tools("C++를 사용한 데스크톱 개발"), WebView2 Runtime(Windows 11은 기본 포함).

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

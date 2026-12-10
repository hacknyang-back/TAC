# HackNyang TAC — 기술 결정 기록

형식: 결정 / 이유 / 상태(확정 · 잠정 = Windows 실측 후 확정)

## D01. 스택: Tauri 2 + Rust(russh) + React/TS + xterm.js — 잠정
- 이유: 터미널 호환성은 xterm.js(VS Code 터미널 엔진)가 이미 검증. Rust 코어로 세션별 비동기 격리가 쉽고 설치 파일이 작다.
- 사용 버전(2026-12 기준): tauri 2.13, russh 0.66.1, russh-sftp 4.0, @xterm/xterm 6.0, React 19, rusqlite 0.37(bundled).
- 확정 조건: Windows 실기기에서 cold start, idle 메모리(WebView2 포함), 타이핑 지연, 1GB 전송을 Xshell/Xftp와 비교한 숫자가 `TEST_MATRIX.md`에 기록될 것.

## D02. 탭(패널)마다 독립 TCP 연결 + 독립 tokio 태스크 — 확정
- 이유: 한 서버가 멈춰도 다른 탭과 UI가 영향받지 않아야 한다. 연결 멀티플렉싱은 쓰지 않는다.
- 검증: e2e_05 (12세션, 하나는 sshd를 SIGSTOP으로 정지, 하나는 KILL. 나머지 10개 응답 유지).

## D03. 탭 복제 = 같은 접속 정보로 새 SSH 연결 — 확정
- 화면·프로세스를 복제하지 않는다. 직접 입력한 비밀번호는 앱 실행 중 메모리에만 두고(복제·재접속·SFTP에 재사용) 종료 시 사라진다. "저장"을 선택한 경우에만 DPAPI로 디스크에 남긴다.

## D04. SFTP는 터미널과 별도 연결 — 확정
- 이유: 대용량 전송이 같은 TCP 창을 점유하면 키 입력이 밀린다. 별도 연결이면 전송 중에도 터미널 지연이 없다.
- 검증: e2e_07에서 1GB 업로드 중 터미널 명령 왕복 시간을 측정.

## D05. SFTP 엔진: russh-sftp 4.0 유지, 대안 ssh2(libssh2) — 잠정
- russh-sftp 4.0은 요청 파이프라이닝을 지원한다(동시 읽기/쓰기 64로 설정).
- Linux loopback 실측은 `TEST_MATRIX.md` 참고. **Windows 실기기 + VMware 대상 1GB 전송이 불안정하거나 Xftp 대비 현저히 느리면 `ssh2` crate로 교체**한다. 교체 범위는 `src-tauri/src/sftp.rs` 한 파일.

## D06. 전송은 임시 파일(`.이름.tacpart`)에 쓰고 완료 후 이름 변경 — 확정
- 이유: 덮어쓰기 도중 실패해도 원본이 남는다. 취소·실패 시 임시 파일을 삭제해 반쪽 파일을 남기지 않는다.

## D07. SFTP 시작 경로: OSC 7 → 창 제목(`user@host: 경로`) → 홈 — 확정
- OSC 7을 보내는 셸이면 그 경로를 쓴다. Ubuntu/Debian 기본 bash는 OSC 7을 보내지 않지만 기본 PS1이 창 제목을 `user@host: 경로`로 설정하므로 그 값을 수동적으로 읽는다. 둘 다 없으면 홈.
- 사용자의 터미널에 `pwd` 같은 명령을 주입하지 않는다. 경로가 서버에 없으면 홈으로 되돌아간다.

## D08. 인증정보: Windows DPAPI(CurrentUser) 전용, 다른 OS는 저장 거부 — 확정
- 평문 대체 저장 없음. 저장된 값은 프런트엔드로 절대 보내지 않고 `hasPassword` 플래그만 보낸다.
- DPAPI는 같은 Windows 계정으로 실행되는 악성코드까지 막지 못한다(문서에 명시).

## D09. Portable: exe 옆에 `portable.flag`가 있으면 `data\` 폴더에 저장 — 확정
- DB, WebView2 프로필 모두 exe 폴더 아래에 둔다. 다른 PC/계정으로 옮기면 DPAPI 복호화가 실패하고, 그 경우 저장값을 지우고 비밀번호를 다시 묻는다(세션 목록은 유지).

## D10. 호스트 키: 자체 SQLite 저장, 최초 확인·변경 시 차단 — 확정
- 변경 감지 시 기본 버튼은 "연결 차단". 사용자가 "새 키로 교체하고 연결"을 직접 눌러야만 교체된다. 검증 끄기 옵션은 없다.
- OpenSSH `known_hosts` 파일과는 공유하지 않는다(LATER 검토).

## D11. 터미널 출력 전달: Tauri Channel(raw bytes) + 4ms 배칭 — 잠정
- 작은 출력(키 에코)은 즉시 전달, 대량 출력은 최대 4ms/256KB 단위로 묶어 IPC 횟수를 줄인다.
- xterm.js WebGL 렌더러 기본 사용, GPU 컨텍스트 손실 시 해당 패널만 DOM 렌더러로 전환. **Windows에서 `yes`/로그 tail 시 FPS·CPU 측정 필요.**

## D12. 클립보드: OSC 52 미지원(의도적) — 확정
- 원격 출력이 로컬 클립보드를 바꿀 수 없다. 복사·붙여넣기는 사용자 조작으로만 일어난다.
- Ctrl+C는 항상 원격 인터럽트. 복사는 Ctrl+Shift+C / Ctrl+Insert / 선택 즉시 복사.

## D13. 드래그 앤 드롭은 앱 내부(HTML5)만 — 잠정
- Tauri의 네이티브 파일 드롭을 켜면 Windows WebView2에서 HTML5 드래그(탭 순서, 패널 간 전송)가 막힌다. v1.0은 TAC 안의 좌우 패널 드래그를 지원한다.
- Windows 탐색기에서 TAC로 직접 끌어 놓기는 LATER (포인터 이벤트 기반 DnD로 바꾸면 양립 가능).

## D14. 비밀번호 인증 실패 시 keyboard-interactive 단일 프롬프트 자동 응답 — 확정
- `PasswordAuthentication no` + `KbdInteractiveAuthentication yes` 서버 호환용. 숨김 프롬프트 1개(Password:)에만 응답한다. OTP 등 다단계는 LATER.

## D15. 문서는 4개로 시작 — 확정
- `CLAUDE.md`, `docs/REQUIREMENTS.md`, `docs/TEST_MATRIX.md`, `docs/DECISIONS.md`. 사용자 매뉴얼·릴리스 노트·CHANGELOG는 Phase 06에서 만든다.

## D16. Windows 빌드 타깃 — 미확정
- 권장: Windows PC에서 `x86_64-pc-windows-msvc` (Tauri 공식 지원, `npm run tauri build`).
- 2026-12-10 Linux 클라우드 환경에서는 MSVC SDK 다운로드가 네트워크 정책으로 막혀 `x86_64-pc-windows-gnu`(mingw-w64)로 교차 컴파일했다. 이 exe는 **Windows에서 실행 검증되지 않았다.** 공식 릴리스는 MSVC 빌드로 한다.

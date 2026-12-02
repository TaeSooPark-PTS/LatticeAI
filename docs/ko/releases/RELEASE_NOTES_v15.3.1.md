[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../releases/RELEASE_NOTES_v15.3.1.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./RELEASE_NOTES_v15.3.1.md)

# Lattice AI v15.3.1 — Native Runtime, Living Studio

릴리스 날짜: 2026-12-02

15.3.1은 15.3.0에서 도입한 코드 샌드박스와 엔진 수명 주기를 강화하는 릴리스입니다. 경계 전체에 대한 설명은 [코드 샌드박스](../SANDBOX.md)를 참고하세요.

## 주요 변경 사항

- **샌드박스는 이제 하네스를 거쳐 안전하게 실패합니다.** `lattice-harness-api`에 `sandbox` 계약(`SandboxIsolation`, `IsolationLevel`, `SandboxBackend`, `SandboxReport`, `SandboxViolation`), `SandboxExecutor::isolation()`, `ExecResult.isolation` / `ExecResult.diagnostics`를 추가했습니다. `lattice-harness::sandbox::GovernedSandbox`는 파일 시스템·네트워크·프로세스 제한 격리를 강제할 수 없으면 실행 전에 거부합니다(`sandbox_denied`). 실행 후에는 격리가 저하된 계층, 시간 초과, 메모리 초과 종료를 분류된 진단으로 기록합니다. 코드 샌드박스 역할 핸들러는 이 경로를 거치며, `GET /harness/status`는 호스트의 `sandbox` 준비 상태를 보고합니다.
- **Linux bubblewrap이 실제 seccomp-bpf 필터를 적용합니다.** 15.3.0은 seccomp를 필수로 표시했지만 `bwrap`에 필터를 전달하지 않았습니다. 15.3.1은 x86_64와 aarch64용 필터를 Rust에서 생성하고, 봉인된 `memfd`를 통해 `--seccomp <fd>`로 전달합니다. 이 디스크립터의 close-on-exec 플래그는 `bwrap` 자식에서만 해제합니다. 필터는 다른 아키텍처의 시스템 콜을 종료하고 x32 시스템 콜, `ptrace`, 마운트, 네임스페이스 생성(`unshare`, `setns`, 네임스페이스 플래그가 있는 `clone`), `bpf`, `io_uring`, 키링, 모듈 로드를 거부합니다. `clone3`은 `ENOSYS`를 반환합니다. `deny_all`에서는 `AF_UNIX` 외 소켓을 거부합니다. `loopback_only`는 이제 호스트 네트워크를 공유하지 않고 전용 네트워크 네임스페이스를 유지합니다. `max_output_bytes`를 넘는 출력은 스풀링하고, 표준 입력을 전달하며, CPU·주소 공간·파일 크기 rlimit를 적용합니다.
- **Windows Job Object가 자식 프로세스와 경합하지 않고, AppContainer가 실제로 적용됩니다.** 자식은 일시 중지 상태로 생성됩니다. `AssignProcessToJobObject`의 결과를 확인하고, 실패하면 자식을 종료하며, 할당에 성공한 뒤에만 `ResumeThread`를 호출합니다. 실행마다 별도의 AppContainer 프로필을 만듭니다(`SECURITY_CAPABILITIES`와 명시적 상속 핸들 목록을 담은 `STARTUPINFOEXW`). 컨테이너 SID에는 읽기·쓰기 루트에 대한 권한만 부여하고 실행 후 회수합니다. `deny_all` / `loopback_only`에서는 네트워크 capability를 부여하지 않습니다. 큰 출력은 핸들과 함께 스풀링합니다.
- **엔진 로드가 상태 조회를 막지 않습니다.** `EmbeddedSlot::load()`는 전용 `load_lock`으로 로드를 직렬화하고, 가중치를 로드하는 동안 슬롯 쓰기 잠금을 잡지 않습니다. 그래서 `snapshot()`, `acquire()`, `is_loaded()`가 바로 반환합니다. 로드가 취소되면 drop 가드가 `starting`을 되돌리고 취소 사실을 기록합니다. 로드 중에 엔진을 끄면 로드된 가중치를 버리고 `Cancelled`를 반환합니다. 엔진 명령 실패는 구조화된 `ActionableError` 본문으로 반환합니다(취소는 `409`).
- **엔진 토글 실패를 UI에서 바로 조치할 수 있습니다.** 네트워크 오류나 4xx/5xx 응답이 오면 `EngineTogglesCard`가 같은 토글을 다시 시도할 수 있는 조치 가능한 오류 대화 상자를 엽니다.
- **도구 수정.** `cargo xtask bump-version`은 이제 JSON 키를 정렬해 다시 직렬화하지 않고 버전 필드만 그 자리에서 고칩니다. `npm run test:integration`은 실제 프런트 도어 확인 후 네이티브 `lattice-host` 통합 테스트를 실행합니다. 이전에는 15.3.0에서 삭제된 Python 통합 테스트 디렉터리를 가리켜 테스트가 하나도 실행되지 않았습니다.

## 업그레이드 안내

- Linux 코드 실행에는 `/usr/bin/bwrap`, `/bin/bwrap`, `/usr/local/bin/bwrap` 중 한 곳에 설치된 `bubblewrap`과 활성화된 비특권 사용자 네임스페이스가 필요합니다. `GET /harness/status` → `sandbox.ready`를 확인하세요.
- Linux와 Windows에서는 `NetworkPolicy::Allowlist`를 강제할 수 없으므로, 하네스가 이제 호스트 네트워크로 실행하지 않고 해당 실행을 거부합니다.
- Windows에서 실행 파일은 `ALL APPLICATION PACKAGES`가 읽을 수 있거나(시스템 바이너리와 `Program Files`는 가능) 권한이 부여된 루트 안에 있어야 합니다.

## 정확한 버전 아티팩트

- `dist/ltcai-15.3.1-py3-none-any.whl`
- `dist/ltcai-15.3.1.tar.gz`
- `ltcai-15.3.1.tgz`
- `dist/ltcai-15.3.1.vsix`
- `src-tauri/target/release/bundle/dmg/Lattice AI_15.3.1_aarch64.dmg`
- `src-tauri/target/release/bundle/nsis/Lattice AI_15.3.1_x64-setup.exe`
- `src-tauri/target/release/bundle/msi/Lattice AI_15.3.1_x64_en-US.msi`

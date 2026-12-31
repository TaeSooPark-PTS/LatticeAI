[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../SANDBOX.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./SANDBOX.md)

# Lattice AI 코드 샌드박스

현재 릴리스: **16.2.0 — Trusted Local Workspace**.

이 문서는 `sandbox_exec` 경계를 설명합니다. 운영체제별로 무엇을 강제하는지, Rust 하네스가 실행 허용 여부를 어떻게 판단하는지, 호출자가 어떤 결과를 받는지를 다룹니다. 기준이 되는 코드는 [`rust/lattice-harness-api/src/sandbox.rs`](../../rust/lattice-harness-api/src/sandbox.rs), [`rust/lattice-harness/src/sandbox.rs`](../../rust/lattice-harness/src/sandbox.rs), [`rust/lattice-sandbox/src/`](../../rust/lattice-sandbox/src/)입니다.

## 하나의 제어 평면

샌드박스 실행은 모두 Rust 하네스를 거칩니다. 실행이 충분히 안전한지를 백엔드가 혼자 판단하지 않습니다.

1. **계약** (`lattice-harness-api`). `SandboxExecutor::isolation(profile)`은 실행 전에 프로필에 대한 `SandboxIsolation` 계획을 반환합니다. 계획에는 백엔드(`macos_seatbelt`, `linux_bwrap`, `windows_job_object`)와 계층별 `IsolationLevel`(`enforced`, `not_applicable`, `unverified`)이 들어 있습니다. 계층은 `filesystem`, `network`, `syscall_filter`, `process_limits`, `app_container`입니다. `ExecResult`에는 실제 적용된 `isolation`과 분류된 `SandboxViolation { kind, detail }` 목록인 `diagnostics`가 담깁니다. 두 필드 모두 값이 없으면 기본값을 쓰므로 이전 IPC 페이로드도 그대로 역직렬화됩니다.
2. **통제** (`lattice-harness`). `GovernedSandbox`는 플랫폼 실행기를 감쌉니다. 실행 전에 파일 시스템·네트워크·프로세스 제한 계층이 모두 `enforced`인지 확인합니다. 하나라도 아니면 `PolicyDenied { action: "sandbox_exec" }`를 반환하고, 조치 가능한 오류 계층은 이를 `sandbox_denied`로 표시합니다. 샌드박스 없이 실행하는 경우는 없습니다. 실행 후 `reconcile`은 백엔드가 격리 정보를 보고하지 않았으면 계획을 채웁니다. 계획에 있었지만 적용되지 않은 계층은 `isolation_downgraded:<계층>`으로 기록하고, `wall_time_exceeded`와 `memory_exceeded`도 기록합니다. 모든 위반은 `wall_time`, `memory`, `filesystem`, `network`, `syscall`, `process`, `isolation`, `other` 중 하나로 분류합니다.
3. **호스트** (`lattice-host`). 코드 샌드박스 역할 핸들러(`rust/lattice-host/src/supervisor/role_handlers.rs`)는 정책 엔진이 `Execute` 동작을 승인한 뒤 `GovernedSandbox<PlatformExecutor>`를 실행합니다. 옵트인 **Blender 5.3.1 `.blend` 공간 내보내기**(`rust/lattice-host/src/gateway/spatial/blender.rs`)도 `--background --factory-startup --disable-autoexec --offline-mode`, SHA-256 TOFU 바이너리 고정, 상수 시간 승인 토큰, `allow_subprocess = false`, `NetworkPolicy::DenyAll` 조건으로 `GovernedSandbox`에서 실행되며, `is_benign_kernel_probe` 허용 목록으로 Seatbelt가 이미 차단한 macOS CoreFoundation/IOKit 초기화 프로브 외의 모든 네트워크·쓰기·실행 위반을 fail-closed로 거부합니다. `GET /harness/status`에는 기본 워크스페이스 프로필 기준의 `SandboxReport`(`backend`, `ready`, `unmet`, `isolation`)가 `sandbox` 필드로 포함됩니다. 그래서 UI와 운영자는 에이전트가 실행을 요청하기 전에 호스트가 무엇을 강제할지 확인할 수 있습니다.

## 플랫폼별 백엔드

| 계층 | macOS (`SeatbeltExecutor`) | Linux (`LinuxBwrapExecutor`) | Windows (`WindowsJobExecutor`) |
| --- | --- | --- | --- |
| 파일 시스템 | 생성된 Seatbelt 프로필, 읽기/쓰기 루트만 허용 | `bwrap --unshare-all`, 시스템 디렉터리 읽기 전용, 읽기 루트 `--ro-bind`, 쓰기 루트 `--bind`, 전용 `/tmp` | 실행마다 AppContainer를 만들고 컨테이너 SID에 읽기 루트는 읽기·실행, 쓰기 루트는 읽기·쓰기·실행·삭제 권한을 부여하며 실행 후 회수 |
| 네트워크 | Seatbelt 네트워크 규칙 | 전용 네트워크 네임스페이스(`deny_all`, `loopback_only`). `deny_all`에서는 seccomp가 `AF_UNIX` 외 소켓도 거부 | `deny_all`·`loopback_only`에서는 네트워크 capability 없음(AppContainer는 루프백도 차단) |
| 시스템 콜 필터 | 해당 없음 | `bwrap --seccomp <fd>`로 전달하는 seccomp-bpf | 해당 없음 |
| 프로세스 제한 | rlimit(CPU, 주소 공간, 파일 크기, 프로세스 수), RSS 감시, 프로세스 그룹 종료 | rlimit(CPU, 주소 공간, 파일 크기), 프로세스 그룹 종료, `--die-with-parent` | Job Object: 프로세스 메모리, 활성 프로세스 수, 닫힐 때 종료, 시간 초과 시 `TerminateJobObject` |
| 환경 변수 | 모두 지운 뒤 프로필 변수만 설정 | `--clearenv`, 고정 `PATH`/`TMPDIR`, 프로필 변수 | 모두 지운 뒤 `SystemRoot`, AppContainer 전용 폴더를 가리키는 `LOCALAPPDATA`/`TEMP`/`TMP`(Windows가 컨테이너 프로세스를 시작할 때 요구함), 프로필 변수 설정 |

`NetworkPolicy::Allowlist`는 bubblewrap과 AppContainer로 직접 강제할 수 없습니다. 16.1.3부터 `rust/lattice-sandbox/src/linux_bwrap.rs`에서 Allowlist의 `--share-net` 폴백을 완전히 제거하고, 이그레스 게이트웨이 없는 비-루프백 Allowlist는 `HarnessError::unsupported`로 명시 거부합니다(루프백 전용 Allowlist는 격리 유지). macOS `rust/lattice-sandbox/src/seatbelt.rs`는 `render_with_gateway_port`를 통해 비-루프백 Allowlist를 `lattice-egress::ChildGateway` 루프백 포트에 고정하거나 `HarnessError::unsupported`로 차단합니다. 공용 `sandbox-exec`·`bwrap` 명령 빌더는 `rust/lattice-base/src/sandbox_cmd.rs`로 단일화되어 `lattice-sandbox`, `lattice-egress`, `lattice-platform-agent`에서 함께 사용합니다.

16.2.0에서는 `rust/lattice-base/src/sandbox_cmd.rs`에 `ExternalModelRootsConfig`, `resolve_read_only_model_roots`, `validate_external_model_path`, `bwrap_ro_bind_args`, `seatbelt_read_only_rules`를 추가해 탐색된 외부 로컬 모델 디렉터리(관리 폴더·Hugging Face 캐시·LM Studio·`LATTICEAI_MODEL_DIRS`/`local_model_discovery.json` 사용자 폴더·명시적 옵트인 `~/Downloads`)를 정규화 검증 후 **읽기 전용**으로만 허용합니다. `rust/lattice-sandbox/src/seatbelt.rs`(`validated_external_model_roots`, `render_with_model_roots`)는 `file-read*`와 범위 제한 `file-read-metadata`만 허용(`file-write*`·`process-exec` 금지)하고, `rust/lattice-sandbox/src/linux_bwrap.rs`(`build_bwrap_spec_with_model_roots`)는 오직 `--ro-bind`(절대 `--bind` 미사용)로 마운트하며 `/`, `..` 순회, 심볼릭 링크 탈출, 미허용 `~/Downloads`를 거부합니다.

### macOS: Seatbelt

- 프로필(`rust/lattice-sandbox/src/seatbelt.rs`)은 `(deny default)`에서 시작합니다. 시스템 런타임 디렉터리, 실행 파일, 읽기 루트의 읽기만 허용하고, 쓰기는 쓰기 루트에만 허용합니다.
- 15.8.0부터 `file-read-metadata`도 같은 방식으로 범위를 제한합니다. 실행은 시스템 링크(`/`, `/private`, `/var`, `/tmp`, `/etc`), 자신의 루트의 정확한 상위 디렉터리(하위 트리가 아닌 리터럴), 읽기 가능 트리, 실행 파일만 `stat`할 수 있습니다. 15.8.0 이전 프로필은 메타데이터 읽기를 어디서나 허용했습니다. 샌드박스 코드는 `~/.ssh/id_ed25519`를 읽을 수는 없었지만, 파일의 존재·크기·변경 시각을 알 수 있었고 홈 디렉터리 트리를 순회할 수 있었습니다. `tests/sandbox.rs::paths_outside_the_roots_cannot_even_be_probed`는 실제 Seatbelt 프로세스로 허용된 루트의 형제 경로가 이제 보이지 않음을 검증합니다.
- **지원 중단 대응 계획.** Apple은 `sandbox-exec`와 `sandbox_init`를 지원 중단(deprecated)으로 표시했지만, 현재 macOS에도 여전히 포함되어 동작하며, 임의 자식 프로세스를 가두는 공개 대체 수단은 없습니다. Lattice는 세 단계로 대응합니다.
  1. **감지.** 실행기는 고정 경로 `/usr/bin/sandbox-exec`만 사용합니다. 이 파일이 없거나 실행에 프로필을 적용할 수 없으면 계획은 `unverified`를 보고하고 `GovernedSandbox`가 실행을 거부합니다. 샌드박스 없이 실행하는 대체 경로는 없습니다.
  2. **영향 범위 격리.** 정책 문장은 하나의 생성기에만 있고 테스트가 생성된 프로필을 검사하므로, 다른 강제 지점으로 옮겨도 정책은 바뀌지 않습니다.
  3. **이전.** 목표는 App Sandbox 헬퍼입니다. `com.apple.security.app-sandbox` 권한을 가진 서명된 XPC 서비스가 실행마다 루트에 대한 보안 범위 북마크를 받는 구조입니다. 이 방식에는 릴리스 빌드에 아직 없는 Developer ID 서명이 필요합니다. 그때까지 macOS 백엔드는 Seatbelt를 유지합니다. 어떤 macOS 릴리스가 이를 제거하면 해당 컴퓨터에서는 `sandbox_exec`가 거부되며, 격리 없이 실행되는 일은 없습니다.

### Linux: bubblewrap과 seccomp

- `bwrap`은 고정 경로 `/usr/bin/bwrap`, `/bin/bwrap`, `/usr/local/bin/bwrap`에서만 찾습니다. 없으면 계획이 `unverified`가 되고 하네스가 실행을 거부합니다.
- 필터는 Rust 코드(`rust/lattice-sandbox/src/seccomp.rs`)가 x86_64와 aarch64용으로 생성합니다. 다른 아키텍처의 시스템 콜은 프로세스를 종료하고, x86_64의 x32 시스템 콜은 `EPERM`을 반환합니다. `ptrace`, `mount`/`umount2`/`pivot_root`와 새 마운트 API, `unshare`, `setns`, 네임스페이스 플래그가 있는 `clone`, `bpf`, `perf_event_open`, `userfaultfd`, `io_uring_*`, 키링 호출, 모듈·kexec 로드, `process_vm_*`, `open_by_handle_at` 등은 `EPERM`을 반환합니다. `clone3`은 `ENOSYS`를 반환하므로 libc가 필터링되는 `clone`으로 되돌아갑니다. `deny_all`에서는 `AF_UNIX` 외 주소 계열의 `socket()`이 `EAFNOSUPPORT`를 반환합니다.
- 컴파일된 프로그램은 `MFD_CLOEXEC | MFD_ALLOW_SEALING`으로 만든 `memfd`에 기록한 뒤 쓰기·확장·축소·추가 봉인을 막도록 봉인합니다. `FD_CLOEXEC`는 fork된 `bwrap` 자식의 `pre_exec`에서만 해제하므로, 동시에 생성되는 다른 프로세스는 이 디스크립터를 상속하지 않습니다. 부모는 생성 직후 디스크립터를 닫습니다.
- 비특권 사용자 네임스페이스가 꺼져 있는 등의 이유로 `bwrap`이 샌드박스를 만들지 못하면 내부 오류로 실패합니다. 샌드박스 없이 실행하는 대체 경로는 없습니다.

### Windows: Job Object와 AppContainer

- 자식 프로세스는 `CreateProcessW(CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT)`로 만듭니다. `STARTUPINFOEXW`에는 `PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES`(AppContainer SID와 capability)와 `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`가 들어 있어, 자식은 파이프 핸들 세 개만 상속합니다.
- `AssignProcessToJobObject`의 결과를 확인합니다. 실패하면 일시 중지된 자식을 `TerminateProcess`로 종료하고 `HarnessError::Internal`을 반환합니다. `ResumeThread`는 할당에 성공한 뒤에만 호출하므로 작업 밖에서 자식 코드가 실행되는 일은 없습니다. 재개되지 않은 일시 중지 자식은 해제될 때 종료됩니다.
- AppContainer 프로필 이름은 `lattice.sandbox.<실행 ID>`입니다. 안전하지 않은 문자는 바꾸고, 64자를 넘으면 해시 접미사를 붙여 줄입니다. 프로필은 실행마다 만들거나(이미 있으면 SID를 유도) 실행 후 삭제합니다. ACL 변경은 실행기 단위로 직렬화합니다.
- 실행 파일은 `ALL APPLICATION PACKAGES`가 읽을 수 있거나(시스템 바이너리와 `Program Files`는 가능) 권한이 부여된 루트 안에 있어야 합니다.
- 샌드박스 안의 프로그램은 디스크의 최상위 폴더를 읽을 수 없는데, Node는 링크를 거기서부터 따라갑니다. 그래서 Windows의 빌드는 `NODE_OPTIONS=--preserve-symlinks --preserve-symlinks-main`으로 실행합니다. pnpm처럼 패키지를 링크로 잇는 프로젝트는 같은 패키지를 두 번 불러올 수 있습니다.

## 출력 스풀링

세 백엔드는 `StreamSpooler`(`rust/lattice-sandbox/src/output.rs`)를 공유합니다. 각 스트림은 `SandboxConfig::spool_ceiling_bytes`까지 수집합니다. 스트림이 `ResourceLimits::max_output_bytes`를 넘으면 수집한 전체 텍스트를 `OutputSpool::persist`(`FileSpool`, `<데이터 디렉터리>/spool/<실행 ID>/`, 권한 `0600`)로 저장합니다. 결과에는 스트림 앞부분, 핸들 이름이 적힌 잘림 안내, 크기와 SHA-256이 포함된 `stdout_handle` / `stderr_handle`이 담깁니다.

## 사전 요구 사항

| 플랫폼 | 요구 사항 |
| --- | --- |
| macOS | `/usr/bin/sandbox-exec`(기본 제공) |
| Linux | 고정 경로 중 하나에 설치된 `bubblewrap`, 비특권 사용자 네임스페이스 활성화. Ubuntu 24.04 이상에서는 AppArmor가 이를 제한할 수 있습니다(`kernel.apparmor_restrict_unprivileged_userns`). |
| Windows | Windows 10 이상(AppContainer, Job Object). 추가 설치는 필요 없습니다. |

설치 후 `GET /harness/status`의 `sandbox.ready`와 `sandbox.unmet`을 확인하세요.

## 테스트

- `cargo test -p lattice-harness-api sandbox` — 계약, 준비 상태, 위반 분류.
- `cargo test -p lattice-harness sandbox` — 실행 전 거부, 결과 보정, 격리 저하 보고.
- `cargo test -p lattice-sandbox` — 두 아키텍처용 seccomp 프로그램(테스트 안의 BPF 인터프리터로 평가), `--seccomp` 인자 위치, Windows 인용 규칙, 환경 블록, AppContainer 이름, 스풀링. `tests/platform_sandbox.rs`는 Linux에서 실제 bubblewrap·seccomp 실행을(bubblewrap이 네임스페이스를 만들 수 없으면 건너뜀), Windows에서 실제 Job Object·AppContainer 실행을 검증합니다. `src/windows_launch.rs`는 작업 할당 실패, 작업 종료, AppContainer 안에서의 자식 프로세스 시작을 검증합니다.

## 작업 공간의 빌드와 테스트

`lattice-agent::tools::bench::CodeBench`가 빌드·패키징 스크립트와 Agent가 쓴 테스트를 실행합니다. 호스트가 `GovernedSandbox`를 넘깁니다. 샌드박스가 없거나 제한을 강제할 수 없으면 아무것도 실행하지 않습니다.

- 스크립트는 자기 작업 공간과 빈 홈 폴더만 읽고 쓰며, 이 컴퓨터 안에서만 통신합니다. 작업 공간에서 바깥 폴더로 이어지는 링크는 따라갈 수 없습니다. 배포 스크립트는 `LATTICEAI_DEPLOY_HOSTS`에 호스트를 적었을 때만 이 샌드박스를 벗어나고, 그 호스트만 여는 게이트웨이 뒤에서 실행됩니다.
- 새로 쓰거나 고친 테스트는 가져오는 파일의 사본에서 네트워크 없이 실행합니다. 그다음 비교를 뒤집거나 반환값을 없애는 식으로 사본을 한 번에 한 곳씩 망가뜨립니다. 한 번도 실패하지 않는 테스트는 아무것도 확인하지 않으므로 파일을 거절하고, 어떤 테스트였는지 모델에 알려 줍니다.
- 코드보다 먼저 쓴 테스트는 실행이 끝나기 전에 다시 판정합니다. `node:test`를 쓰는 JavaScript·TypeScript와 `unittest`나 일반 `test_*` 함수를 쓰는 Python을 지원합니다. 그 밖의 테스트, 통과하지 않는 테스트, 검사할 코드를 찾을 수 없는 테스트는 판정하지 못한 채로 두고 실행을 `NEEDS_REVIEW`로 끝냅니다.
- Node.js나 Python이 작업 공간 밖에 설치되어 있어야 합니다.

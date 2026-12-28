# V159 현재 아키텍처

## 결론

V159는 두 경로 모두 Python 소스를 기계어로 빌드하는 AOT 컴파일러다. 기본 CLI 경로는 정적 타입 계약을 갖는 Python 부분집합을 Rust 값과 호출로 변환한다. `--compat-native`는 Python 함수와 모듈 본문을 네이티브 함수로 생성하고, 생성된 함수가 런타임의 `Value`, 객체 조회, 인자 바인딩, 예외 및 GC API를 호출한다. 혼합 실행은 이 호환 경로에서 증명에 성공한 일부 연산과 영역에 정적 코드를 추가한다. FastAPI의 상당 부분은 이 호환 실행 모델을 사용한다.

```mermaid
flowchart TD
    A[Python 소스와 프로젝트 모듈] --> B{CLI 실행 모드}
    B --> C[타입 검사와 범위 및 효과 분석]
    B --> D[호환 파싱과 모듈 인벤토리 분석]
    C --> E[타입 AST 코드 생성]
    D --> F[호환 AST 코드 생성]
    G[Semantic IR 영역 분석] --> E
    G --> F
    E --> H[rustc AST 주입]
    F --> H
    H --> I[rustc HIR와 MIR 및 LLVM]
    I --> J[플랫폼 네이티브 실행 파일]
    J --> K[타입 런타임 도우미]
    J --> L[호환 런타임과 HTTP 브리지]
```

| 단계 | 실제 구현 | 의미 |
| --- | --- | --- |
| 모드 선택 | `compiler/src/main.rs:97`, `compiler/src/main.rs:133` | 기본 타입 경로와 호환 경로는 사용자가 선택한다. 타입 검사 실패 시 CLI가 전체 앱을 호환으로 다시 컴파일하는 동작은 없다. |
| 프로젝트 구성 | `compiler/src/modules.rs`, `compiler/src/compat_codegen.rs` | 타입 경로는 프로젝트의 모듈을 분석하고 호환 경로는 인벤토리, 포함 모듈, 모듈 출처와 정적 초기화 함수를 사용한다. |
| 실제 코드 생성 | `compiler/src/backend.rs:726`, `compiler/src/backend/ast_metrics.rs` | AST 주입 뒤 rustc의 검증, 최적화 및 링크를 거친다. 일반 빌드에서 Rust 소스 파일을 중간 산출물로 쓰지 않는다. |
| 호환 모듈 빌드 | `compiler/src/backend/compat_batches.rs` | 프로젝트 모듈 수가 임계치를 넘으면 라이브러리 배치로 나눈 뒤 루트 실행 파일과 링크한다. |
| 런타임 연결 | `compiler/src/backend.rs:115`, `compiler/src/backend.rs:174` | 타입 런타임을 `--extern`으로 전달한다. 호환 경로에는 별도 호환 런타임과 필요한 서버용 라이브러리가 추가된다. 전달된 라이브러리와 최종적으로 링크된 심볼은 구분해야 한다. |
| 모듈 초기화 | `web-compat-runtime/src/modules.rs:349`, `web-compat-runtime/src/modules.rs:446` | 컴파일된 모듈 콜백을 등록하고 수입 시 실행한다. 등록된 정의 수, 실행된 모듈 수, 캐시된 코드 객체 수는 각각 다른 지표다. |

## 재현 기준

- 작업 폴더는 V159 Linux 이미지의 `overlay.sha256`에 나열된 제품 입력과 대조했다. 불일치 경로는 `web-compat-runtime/src/heap/object_identity.rs` 한 곳이다. V159 작업 기록상 이미지 빌드 뒤 테스트를 조정한 파일이며, 기존 이미지의 전체 소스는 대조 과정에서 다시 추출하지 않았다. 결과는 `target/architecture-review-v159/v159-source-check.json`에 있다.
- FastAPI 이미지의 앱과 모듈 인벤토리 해시는 `target/compat-linux-fastapi-projected-original-http-semantic-ir-v159/launch-plan.json`과 이미지 내부 `/app/evidence/`에 기록되어 있다. Linux 동적 의존성 목록도 이미지에 남는다.
- 시스템 동작 변경 없이 소스와 기존 계측을 읽고 벤치마크와 분석 도구를 추가했다. 실측은 환경과 실행 모드별로 기록한다.
- 점검 전후 제품 입력 1,327개 해시가 일치했다. `target/architecture-review-v159/workspace-after-check.json`. Windows에서 다시 실행한 컴파일러 lib 테스트 71개와 호환 런타임 lib 테스트 89개가 통과했다. `target/architecture-review-v159/tests-windows.log`.

## 실행 경계

- 호환 함수의 보통 실행은 AOT로 생성된 Rust 호출이다. 수입된 제한적 동적 기능의 해석과 호환 런타임의 상태 기반 코루틴은 별도 경로다. 실행 파일 하나가 생성된다는 사실만으로 일반 Python 객체 동작이 정적으로 확정되지는 않는다.
- 혼합 영역이 거절되면 기존 호환 본문이 실행된다. 네이티브 진입 여부는 호출 가능한 객체, 값 범위, 객체 레이아웃, 예상된 클래스와 필드, 오버플로 및 부작용 순서의 증명에 의존한다.
- 기존 아키텍처에서 지킬 부분은 AOT 모듈 초기화, CPython 독립 실행, 의미론적 호환 경로, 단일 영역의 검증된 빠른 코드 생성이다. 앱 요청에서 혼합 영역을 잇는 기능과 호환 런타임의 메모리 기반은 별도 구조 검토가 필요하다.
- 서버는 `NativeRequestPlan`을 ASGI `scope`나 WSGI `environ` 생성 전에 시도할 수 있다. 원본 앱은 자동 설치된 전체 계획이 없어 호환 세션과 컨텍스트를 생성한 뒤 `run_asgi` 또는 WSGI 실행으로 들어간다. 실행기 기반과 실제로 생성된 계획의 범위를 구분한다. `web-compat-server/src/server.rs:188`, `web-compat-server/src/server.rs:227`, `web-compat-server/src/server.rs:365`.

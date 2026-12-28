# 01. 컴파일러 아키텍처

**상태: 아키텍처 방향 승인 권고, R01~R08의 연결 계약 반영.** Linux x86-64 독립 AOT, 자체 HIR/MIR, 별도 `pyrustc-native` CLI, 선택적 C ABI, 레거시 병행을 유지한다. 제품 착수는 최종 설계 승인 이후다.

## 현재 경로와 교체 지점

| V159 근거 | 실제 동작 | V160 처리 |
| --- | --- | --- |
| `compiler/src/main.rs:97`, `compiler/src/main.rs:167` | 타입 경로와 `--compat-native`를 선택한 뒤 기존 백엔드에 연결한다. | 별도 신규 엔트리포인트를 만들고 기존 명령 계약을 보존한다. |
| `compiler/src/parsing.rs:145`, `compiler/src/parsing_depth.rs` | Python AST와 소스 위치를 생성하고 파서 깊이와 비용을 제한한다. | 렉서·파서·소스 위치 및 입력 제한을 독립 프런트엔드로 이동해 두 경로가 사용한다. |
| `compiler/src/frontend.rs:97`, `compiler/src/modules.rs:107` | 분석 결과 `Program`은 AST, 타입·서명·클래스, 모듈 초기화와 SDK 데이터를 함께 보유한다. | 식 타입, 선언 및 스코프 알고리즘을 재사용한다. 전체 `Program`을 신규 백엔드 입력으로 의무화하지 않는다. |
| `compiler/src/semantic_ir.rs:28`, `compiler/src/semantic_ir.rs:57` | 순서 있는 식·호출 중심의 `Region`과 `ValueId`를 사용한다. | 평가 순서, 출처와 값 ID의 개념을 유지한다. 새 HIR/MIR에 일반 제어 흐름, 효과, 오류와 place를 추가한다. |
| `compiler/src/backend.rs:47`, `compiler/src/backend.rs:294`, `compiler/src/backend.rs:733` | 호환 경로는 타입 스켈레톤을 사용해 설정을 재사용하고 생성 Rust AST를 `rustc_driver`에 주입한다. | 새 오브젝트 생성과 링크 경로를 이 드라이버와 분리한다. 기존 V159는 주로 Rust AST를 메모리로 주입하며 일반 빌드에서 `.rs` 파일을 중간에 쓰지 않는다. |
| `compiler/src/backend/compat_batches.rs`, `compiler/src/native_request_plan.rs` | 호환 모듈 배치와 원본 앱의 라우트·응답 투영 진단을 제공한다. | 기존 배치와 앱 실행은 유지한다. 신규 컴파일러는 라이브러리 전용 예외 처리 없이 공통 모듈·효과 모델을 확장한다. |
| `web-compat-runtime/src/heap.rs:1939`, `web-compat-runtime/src/modules.rs:446` | 호환 루트와 모듈 수입 등의 동작을 런타임이 담당한다. | 선택적 C ABI 브리지에서 기존 런타임 서비스를 재사용한다. |

V159는 AOT로 동작한다. 신규 경로에서 바꾸는 것은 AOT 여부가 아니라 **애플리케이션의 저수준 표현을 결정하고 검증하는 주체**다. 생성 Rust에서 검사되던 메모리, 참조 및 예외 조건을 pyrustc의 IR 검증과 코드 생성 규약으로 옮긴다.

## 목표 파이프라인

```mermaid
flowchart TD
    A[Python 소스와 프로젝트 입력] --> B[공유 파서와 소스 맵]
    B --> C[HIR 이름 해석과 Python 효과]
    C --> D[타입 범위와 호출 효과 분석]
    D --> E[MIR 생성과 레이아웃 선택]
    E --> F[MIR 검증과 최적화]
    F --> G[LLVM IR 검증과 최적화]
    G --> H[타깃 ELF 오브젝트]
    H --> I[Linux 링크 드라이버]
    J[사전 빌드된 선택적 C ABI 런타임] --> I
    I --> K[네이티브 ELF]
```

| 제안 모듈 | 책임 | 의존성 방향 |
| --- | --- | --- |
| 공유 프런트엔드 | 파서, 진단, 소스 맵, 선언·스코프, 정적 모듈 검색 | LLVM 및 `rustc_private`에 대한 의존성 0개 |
| HIR·의미 분석 | 이름과 평가 순서, 의미 타입, 호출 그래프·효과 요약, 컴파일 오류 | 프런트엔드와 IR ID 사용 |
| MIR·배치 분석 | 블록/엣지, 물리 표현, 주소, 탈출, 오류/정리, 타깃 중립 검증 | HIR 분석 사실 및 명시적 `TargetLayout` 사용 |
| 신규 LLVM 백엔드 | `VerifiedMir` 입력으로 LLVM IR, 최적화 및 오브젝트 출력 | LLVM 도구 또는 C API는 이 모듈에만 연결 |
| 드라이버·링커 | 출력 요청, 도구체인 해석, 제품 증거, 런타임 필요성 검사, 링크 | 검증된 아티팩트와 타깃 링크 정책 사용 |
| 런타임 브리지 | 기존 `Heap`과 루트 수명, 오류 코드, C 호출 | 생성 코드와는 C 헤더 계약으로만 연결 |

제안 CLI는 독립된 `pyrustc-native`다. 기존 `pyrustc`가 사용하는 `rustc_private` 의존성을 신규 실행 파일에 링크하지 않도록 빌드 경계를 둔다. 예시는 승인 후의 인터페이스 스케치다.

```rust
trait ObjectBackend {
    fn emit(&self, mir: &VerifiedMir, options: &EmitOptions)
        -> Result<EmittedArtifacts, BackendDiagnostic>;
}

struct LinkRequest {
    objects: Vec<ObjectPath>,
    target: TargetSpec,
    imports: ExternalSymbols,
    runtime: RuntimeRequirement, // 도달 가능한 버전 지정 서비스 집합
}
```

`VerifiedMir`는 최종 검사로 봉인된 불변 스냅샷이다. 수정이 필요하면 새 revision에서 재분석·재검증한다. `TargetSpec`은 triple, CPU 기능, relocation 및 데이터 배치의 출처를 가진다. 드라이버는 물리 MIR을 만들기 전에 타깃 서비스에서 배치를 가져오고, MIR은 LLVM 포인터 없이 동일 타깃의 배치 ID와 결과만 참조한다. 검증 전 MIR, LLVM 값 포인터, V159 `Program` 및 호환 `Value`를 공용 드라이버 인터페이스에 노출하지 않는다. `RuntimeRequirement`는 도달 가능한 사용에서 계산한다. V160의 선택 서비스는 `CompatBridge@1` 하나이며 순수 프로그램의 집합은 비어 있다. 플랫폼 libc와 CRT는 선택적 언어 런타임에 포함하지 않는다.

## 모듈과 의미 보존

V160 최초 마일스톤은 단일 소스 세계를 컴파일한다. 같은 구조를 여러 모듈로 확장할 때 `ModuleId`와 `SymbolId`로 이름을 연결하고 소스 단위 및 선언 해석을 유지한다. 수입 순서와 한 번의 초기화를 증명할 수 있는 닫힌 모듈부터 후속 검증에 포함한다. 초기화 중 참조 가능한 전역, 순환 수입 또는 외부 재바인딩은 별도 계약과 실험이 필요하다. 라이브러리 로딩과 초기화가 필요한 앱에서는 기존 호환 모드로 별도 빌드를 선택한다. 신규 빌드에 대한 자동 전환은 없다.

신규 CLI에만 Native `checked-i64` 계약을 기본으로 사용한다. Python Subset은 명시적으로 선택하고 모드는 HIR·MIR·ABI 서명과 빌드 영수증에 전달한다. 컴파일 과정의 의미 기준은 Python 3.14이며, 배포 LLVM과 제품 코드 생성 경로는 `06`의 검증된 단일 API 구성을 따른다.

## 결정 대안

- **기존 컴파일러 프로세스에 새 백엔드 플래그를 추가.** 초기 CLI 구현이 간단하다. 현재 crate의 `rustc_private`가 신규 컴파일러의 설치·실행 의존성으로 남을 수 있다.
- **공유 프런트엔드와 독립 신규 드라이버.** 첫 단계에서 파서·진단·분석 의존성을 추출해야 한다. 독립 컴파일과 V159 회귀를 각각 검증할 수 있고, Rust AST 경유가 자식 프로세스와 라이브러리 양쪽에서 분리된다. V160의 제안이다.
- **새 프런트엔드까지 전체 재구현.** 이행 제약이 줄어드는 대신 기존 파서, 소스 매핑, 타입 조사 및 회귀 사례를 재구현해야 한다. 현재 소스에서는 필요한 범위를 단계적으로 추출할 수 있는 지점이 확인됐다.

주요 제약은 프런트엔드의 현재 구조적 결합이다. `frontend.rs`, `modules.rs`, `compat_imports.rs`의 AST와 선언 처리의 의미가 일치하는지 먼저 확인한다. 마이그레이션 방향과 승인 게이트는 `07-migration-roadmap.md`에 있다.

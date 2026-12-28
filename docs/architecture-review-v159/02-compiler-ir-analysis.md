# V159 IR과 정적 분석

| 층 | 실제 표현 | 적용 범위 |
| --- | --- | --- |
| Python 구문 | `rustpython_parser` AST 및 소스 범위 | 두 경로가 Python 구문과 평가 순서를 여기서 읽는다. |
| 타입 분석 결과 | `Program`, `Type`, 함수 서명과 인자 배치, 표현식 타입, 클래스 및 효과 정보 | 타입 경로. `compiler/src/frontend.rs:72`, `compiler/src/frontend.rs:97`, `compiler/src/types.rs:11`. 타입 모델은 선언과 연산을 표현한다. 물리적 크기와 정렬은 Rust 레이아웃이 결정한다. |
| Semantic IR | 순서 있는 `Region.instructions`, `ValueId`, 입력과 출력, `ReadLocal`, 정수 산술, `ResolveCallee`, `Call`, 필드 번호 및 투영 연산 | `compiler/src/semantic_ir.rs:28`, `compiler/src/semantic_ir.rs:57`. 한정된 식과 루프·레코드 패턴을 구성한다. 범용 CFG, SSA의 합류 값, 소유권·탈출·별칭·예외 엣지, 코루틴 대기 상태를 한곳에서 표현하는 프로그램 IR은 아직 없다. |
| 생성 Rust AST | 생성 함수, 값·오류 분기, Rust 타입과 도우미 호출 | 두 경로의 공통 입력은 Rust AST다. 이 단계에서 Python 동작의 런타임 표현이 상당 부분 고정된다. |
| rustc IR | Rust HIR, MIR, LLVM IR, 기계어 | Rust 언어의 의미를 최적화한다. 동적 조회와 외부 런타임 콜백을 도메인 지식 없이 자동으로 Python 정적 호출로 바꾸기 어렵다. |

## 확인된 분석 범위

- **타입과 모듈.** 타입 경로는 함수 선언, 표현식 타입, 제어 흐름에 따른 좁히기, 클래스 필드와 초기화, 프로젝트 모듈을 분석한다. `compiler/src/frontend.rs:481`, `compiler/src/frontend.rs:987`, `compiler/src/frontend.rs:3936`. 호환 경로가 타입 분석 `Program`을 받는 구조는 아니다. `compile_compat`는 드라이버에 `pass`를 분석한 스켈레톤과 실제 호환 프로젝트를 전달한다. `compiler/src/backend.rs:46`.
- **호출.** `ResolveCallee`는 함수 인자보다 먼저 평가한다. 타입 생성기는 안정 함수 또는 모듈 상태 검사 뒤 `py_fn_*`를 직접 호출한다. 인자는 구체 타입이고 프로젝트 문맥 `py_ctx`가 추가된다. 호환 정수·레코드 영역은 런타임에서 진입 전제를 검사한다. `compiler/src/semantic_ir.rs:34`, `compiler/src/backend/semantic.rs:6`.
- **레이아웃.** 호환 레코드 영역은 클래스 종류, 예상 배치, 필드와 정수 폭을 검증한 후에 번호가 붙은 필드를 사용한다. 타입 경로는 클래스 Rust 표현을 별도 생성한다. 두 경로가 전 프로그램의 공통 객체 레이아웃을 도출하는 구조는 아니다. `compiler/src/semantic_ir/records.rs`, `compiler/src/compat_codegen/records.rs:110`, `web-compat-runtime/src/heap/source_records.rs`, `compiler/src/backend/classes.rs`.
- **수명과 탈출.** 타입 경로에 `OwnedList`, `OwnedMap`, 소유권 강제 모드 및 분석이 있다. 호환 경로에는 지역 슬롯과 제한적 포착·탈출 판정, 레코드 루프의 사용 조건이 있다. 일반 호출 그래프에서 대여와 탈출을 전파하는 공통 분석은 확인되지 않았다. `compiler/src/ownership.rs`, `compiler/src/backend/owned_maps.rs`, `compiler/src/semantic_ir/loops.rs`.
- **상수와 죽은 코드.** 타입 확인에서 상수 종류, 숫자 범위 및 분기를 확인하는 코드가 있고, 생성된 MIR/LLVM에서 Rust 상수 전파와 죽은 코드 제거가 수행된다. Semantic IR 전체의 독립적인 범용 최적화 패스는 확인되지 않았다. 서버 초기화에서 완성된 라우터나 의존성 객체 그래프를 전체 프로그램 정적 타입 사실처럼 읽는 기능도 검증되지 않았다.
- **가드와 상태 복구.** 레코드 루프는 부작용이 없는 로컬 복사본에서 네이티브 계산을 시험한다. 값 범위가 맞고 계산이 끝나면 호환 상태에 필요한 쓰기를 반영한다. 실패 시 원래 본문이 실행된다. 부작용 있는 구간에 동일한 재실행 방식을 적용하면 사용자 코드가 두 번 실행될 수 있다. `compiler/src/compat_codegen/records/reduction.rs:5`, `compiler/src/compat_codegen/records/reduction.rs:216`.

## Python 의미론 분류

| 기능 | 분류와 적용 조건 |
| --- | --- |
| 지역 스칼라와 정적 호출 | 정적 처리 가능. 실제 타입 증명, 암묵적 수치 변환 규칙과 호출 대상의 안정성이 필요하다. |
| 임의 정밀도 `int` | 조건부 네이티브 처리. 호환 `BigInt`의 값과 예외 동작이 유지되는 범위에서만 좁은 연산을 선택한다. 타입 경로의 고정 폭 오버플로 정책은 별도의 계약이며 Python 전체와 구분한다. |
| 함수 재바인딩, monkey patch, descriptor | 호환 처리 또는 guards 이후 특수화. 불명확한 호출, 재진입, 프레임 관찰, 대기 중 외부 변경은 가드의 유효 범위를 제한한다. |
| 동적 속성, `id`, 동일성, 약한 참조, 순환 | 조건부 네이티브 처리 또는 런타임. 표현 변환 뒤 관찰 시에도 동일한 객체 계약이 성립해야 한다. |
| `locals()`와 프레임 | 필요할 때 관찰 가능한 상태를 만들어야 한다. 모듈 범위나 동적으로 캡처되는 변수에는 정적 슬롯과 다른 처리가 필요할 수 있다. |
| generator, async/await | 상태 머신 변환이 가능하다. 호환 `suspension.rs`와 타입 `backend/asyncs.rs`, `backend/generators.rs`의 구현이 별도이며, 중단과 재개를 가로지르는 공통 수명 IR은 확인되지 않았다. |
| 예외, 취소와 `finally` | 네이티브 오류 표현으로 전달할 수 있다. 관찰되는 예외 타입, 원인 체인, cleanup 순서와 traceback은 보호할 계약이다. |
| `eval`과 `exec` | 지원 정책 검토가 필요하다. 호환 생성기는 일부 환경과 입력 유형을 다루는 특수 경로가 있다. 임의 동적 실행을 타입 컴파일 계약에 포함한다고 볼 근거는 없다. `compiler/src/compat_codegen.rs:1216`. |

## 우선 설계 과제

타입과 효과가 남아 있는 단계에서 호출 종류, 값 저장 표현, 별칭과 수명, 각 `await`·예외·반환의 후속 블록을 명시하면, 호환 조회로 낮춘 뒤 정보를 재추론할 필요가 줄어든다. 지역 특수화에 쓰이는 기존 `ValueId`와 소스 범위는 재사용할 수 있다. 실제 기능 확대 전 두 백엔드가 동일한 정수·레코드 사례에서 같은 표현과 호출 결정을 공유하는지 검증해야 한다.

# 03. 중간 표현 설계

**상태: R02·R03·R04·R06 반영, 재리뷰 대기.** HIR과 MIR의 책임 분리를 유지하고, 저수준 판단에 필요한 증명과 최종 검증 경계를 추가한다. V159 `compiler/src/semantic_ir.rs:28`의 순서 있는 연산과 값 ID를 활용한다.

## 세 단계의 책임

| 층 | 보존하는 의미 | 다음 단계 이전에 확정할 내용 |
| --- | --- | --- |
| AST | 구문, 원래 이름과 위치, 선언 구조 | 구문 유효성 및 소스 매핑 |
| HIR | 이름 해석 결과, Python의 수치·호출·조회·대입 의미, 평가 순서와 효과 | 의미 타입, 확정/동적 타깃, 연산 효과, 실패 가능성, layout·alias·escape에 필요한 사실 |
| MIR | 물리 타입과 명시적 CFG, SSA 값, 가변 메모리 place, 오류 엣지, 라이브 핸들, 타깃 레이아웃 | 지배 관계, 인자·반환 규약, 유효 주소/수명, 필요한 검사·cleanup, 런타임 사용 여부 |

AST를 곧바로 LLVM으로 낮추면 이름 조회·타입·예외 판단이 LLVM 코드 생성 안에 들어간다. 단일 고수준 IR만 두면 물리 표현과 생존 검증이 모호해진다. HIR과 MIR 사이에 별도 SSA/저수준 IR을 추가하는 대안도 검토했다. V160에서는 블록 인자와 물리 표현을 포함한 MIR로 요구를 충족한다. 서로 다른 타깃에서 같은 합법화 패턴이 반복되거나 여러 백엔드가 실제로 요구할 때만 별도 저수준 층을 추가한다.

## HIR과 분석 사실

아래 Rust 자료구조는 인터페이스 스케치다. `Id`는 컨테이너 내부 stable ID다. IR은 LLVM 포인터를 포함하지 않는다.

```rust
struct HirFunction {
    def: FunctionId,
    params: Vec<HirParam>,
    return_ty: SemanticTypeId,
    body: HirBlockId,
    source: SourceSpan,
}

struct HirCall {
    callee: ExprId,            // 평가 순서상 인자보다 앞선다.
    positional: Vec<ExprId>,
    binding: CallTarget,       // Direct, NeedsGuard, Dynamic
    source: SourceSpan,
}

struct FunctionFacts {
    result_type: SemanticTypeId,
    result_range: IntRangeFact,
    effects: Effects,
    parameter_access: Vec<AccessSummary>,
    returned_alias: AliasResult,
    required_assumptions: Vec<AssumptionId>,
}
```

효과는 `MayRaise`, `MayAllocate`, `MayMutate(place/unknown)`, `MayCapture`, `MayObserveIdentity`, `MayCallUnknown`, `MaySuspend`와 같이 실제 변환에 필요한 단위로 모델링한다. V160에서 구현하지 않는 효과도 분석에선 보수적으로 표현한다. 특히 알 수 없는 외부 호출은 메모리 변경, 객체 탈출과 바인딩 무효화가 가능하다고 본다. `SourceSpan`은 원래 모듈과 바이트 오프셋을 사용한다.

함수 분석은 닫힌 직접 호출 그래프의 위상 순서와 명확한 인자·반환 사실을 사용한다. 모듈 선언은 `ModuleId`, 함수는 `FunctionId`, 지역은 `LocalId`로 연결한다. 초기 재귀 SCC는 요약이 필요한 변환을 거절한다. 이후에는 격자 기반 고정점, 반복 회수 제한, 보수적 widening 및 요약 캐시 key로 확장한다. 효과에 기반한 devirtualization은 계산 이전에 대상이 이미 관찰되는 의미를 지켜야 한다.

## MIR 자료구조와 불변식

```rust
struct MirBody {
    signature: PhysicalSignature,
    layout: TargetLayoutId,
    blocks: Vec<BasicBlock>,
    places: Vec<PlaceDecl>,
    entry: BlockId,
}

struct BasicBlock {
    params: Vec<(ValueId, PhysicalTypeId)>, // 선행 블록의 인자로부터 오는 SSA 값
    instructions: Vec<Instruction>,
    end: Terminator,
}

enum Terminator {
    Branch(Edge),
    If { condition: ValueId, then_: Edge, else_: Edge },
    Checked { op: CheckedOp, success: ResultEdge, error: ErrorEdge },
    CallTry { target: CallTarget, args: Vec<ValueId>, success: ResultEdge, error: ErrorEdge },
    Guard { predicate: ValueId, yes: Edge, failure: GuardFailure },
    Return(ReturnValues),
    ReturnError { error: ErrorOperands },
}
```

- 값은 SSA로 표현한다. 병합은 블록 인자로 표현하며 LLVM에서 PHI가 된다. 주소가 없어도 되는 지역은 SSA로 유지한다. 주소가 필요한 레코드와 변경 가능한 지역은 `PlaceId`와 필드 투영을 갖고, `Load`/`Store`를 명시한다. 최초 구현에서 많은 스칼라 로컬을 alloca로 생성하더라도 주소 비탈출·우세 조건을 검증한 뒤에만 승격한다.
- 정수 op에는 물리 타입과 필요한 근거 참조 `ProofId`가 있다. `CheckedOp`는 정상·오류 엣지를 가진다. ABI와 메모리에서 필요한 표현 변환은 구체적인 MIR 명령으로 나타낸다. SSA `ValueId`의 타입과 주소 저장의 `PlaceId`/`TypeLayoutId`는 `04`의 규약을 따른다.
- 스택 place는 `StorageLive`/`StorageDead`, 핸들은 `AcquireHandle`/`ReleaseHandle`, 내부 대여는 place와 구간으로 나타낸다. `Materialize`는 런타임 효과와 새 루트를 갖는 실패 가능 연산이다. `CallTry` 및 `ReturnError`는 정상 값과 오류 payload 접근을 분리한다.
- `ResultEdge`는 정상 실행에서 처음 정의되는 값과 이미 라이브인 인자를 성공 블록에 전달한다. `ErrorEdge`는 동일한 방식으로 오류 코드와 소스 위치를 전달한다. `ErrorOperands`는 현재 블록을 지배하는 값 또는 상수다. 두 종류의 payload는 서로 반대 엣지에서 사용할 수 없다.
- `GuardFailure`는 V160에서는 오류 또는 제한된 호출 경계의 거절이다. 향후 `ResumeCompatibility`는 평가된 값, 다음 실행 위치, 현재 예외·cleanup 상태를 표현할 검증 가능한 상태 전달 계약이 있을 때 도입한다. 사용자 코드가 실행된 뒤 함수 시작으로 재진입하는 경로는 금지한다. 루프 전체 실행을 retry하는 형태의 암묵적 fallback도 생성하지 않는다.

### MIR 검증 계약

LLVM verifier는 LLVM 모듈의 구조와 타입을 검사한다. pyrustc의 MIR 검증기는 **그 전에** Python 의미와 저수준 메모리·산술·자원 사용의 전제를 검사한다.

| 검증 영역 | 반드시 성립하는 불변조건 |
| --- | --- |
| SSA·CFG | 블록 종료점은 하나이며 선행·후속 엣지가 일치한다. SSA 정의는 사용 지점을 지배하고, 성공·실패 엣지에서 처음 생기는 값은 해당 엣지에서만 접근한다. 블록 인자의 개수와 물리 타입이 일치한다. |
| 타입·호출 규약 | 모든 연산자와 값의 물리 타입, 정렬, 서명, 인자 순서·개수, 반환 payload와 호출 규약이 일치한다. 선언과 정의, 타깃 및 언어 모드를 대조한다. |
| 메모리·주소 | `Load`/`Store`에서 저장소가 살아 있고 읽기 전에 관련 필드가 초기화됐다. 주소 출처는 검증된 place, 정적 저장소 또는 명시적 ABI 인자로 추적된다. 접근 전체 폭이 해당 객체/필드의 범위와 정렬 안에 있어야 한다. `PlaceId`와 파생 주소는 `StorageDead` 뒤 사용하지 않는다. |
| 산술·속성 | 정수 폭과 변환을 확인한다. unchecked 좁힘·`nsw`·`nuw`는 검증된 범위 근거가 필요하다. `sdiv`/`srem`은 0과 `MIN/-1`이 배제된 경로에서만 나온다. `inbounds`, `nonnull`, `noalias`, `dereferenceable`, `noundef`와 `unreachable`도 각각 증명한 계약에서만 나온다. |
| 별칭과 가드 | 가드가 사용을 지배하고 그 전제를 바꿀 수 있는 쓰기, 호출, 재진입 또는 미지 효과가 사이에 없다. 두 주소가 같은 객체일 수 있으면 배타성에 기대는 속성을 쓰지 않는다. |
| 소유권과 정리 | 이동 이후 이전 소유자를 사용하거나 해제할 수 없다. 각 자원은 모든 도달 가능한 정상·오류 종료에서 정확히 한 번 해제되거나 계약대로 반환된다. 이중 해제, 살아 있는 대여의 소유 root 해제 및 종료된 컨텍스트 사용을 거절한다. |
| 서비스 | 연결할 서비스 집합은 도달 가능한 호출과 값에서 계산하며 MIR, 배포 영수증, 링커 입력이 일치한다. 순수 프로브의 선택적 언어 런타임 서비스 집합은 비어 있어야 한다. |

### 분석 근거와 변경 규칙

```text
FactId #17
  kind: SignedAddFits(I64, %cursor, 1)
  origin: RangeAnalysis + branch(test -> body)
  uses: next.add_exact
  dependencies: {CFG, SSA definitions, loop induction}
  scope: function sum_to, revision 12, dominated by test -> body
```

`ProofId`는 주석이 아니라 해당 MIR에서 검증 가능한 사실을 가리킨다. 최소 레코드는 종류, 주체, 출처, 타깃·함수 revision, 지배하는 가드 또는 유효 구간, 의존 분석을 포함한다. 문자열 설명은 진단 덤프일 뿐 허용 근거가 될 수 없다. 검증기는 제한된 규칙으로 근거를 다시 계산하거나 검사한다. 예를 들어 범위 표의 결과를 그대로 신뢰하는 대신 상수, 비교의 성공 엣지, checked 연산과 제한된 유도 변수 규칙의 전제를 확인한다. 증명이 확인되지 않으면 Native에서는 허용된 checked 표현으로 남기고, Python Subset에서 정확한 대체 경로가 없으면 진단한다.

첫 버전의 무효화 단위는 **변경 함수의 관련 분석 전체와 종속 호출자 요약**이다. 패스는 CFG, SSA, place/쓰기, 호출/효과, 타입·배치 가운데 바꾼 범주를 선언한다. 선언에 없는 의존성 보존을 가정하지 않는다. CFG 재작성은 우세·범위·liveness, 값이나 정의 변경은 해당 값의 정적 사실, 호출/쓰기는 관련 효과·alias·escape 및 가드 전제를 무효화한다. 타깃이나 언어 계약 변경은 레이아웃·서명·범위 결과를 다시 만든다. revision이 다른 `ProofId`는 명시적 재분석·검증 전까지 읽을 수 없다.

### `VerifiedMir` 경계

변환은 수정 가능한 검증 전 MIR에서 수행한다. 패스가 추가되거나 코드가 변경되면 영향을 받은 사실을 무효화하고 재계산한다. 마지막 검사에서 `VerifiedMir`는 MIR, 분석 근거, 타깃·모드 키의 **불변 스냅샷**을 소유한다. 생성자는 검증기 내부에만 두고, 외부에는 읽기 참조만 제공한다. `&mut` 또는 내부 가변성으로 함수·타입·증명 표를 바꿀 수 없다. 추가 편집에는 새 수정 가능한 IR을 만들어 revision을 올리고 같은 검증 절차를 다시 거친다. LLVM은 이 스냅샷만 받고 Python 의미나 보호 경로를 재추론하지 않는다.

## 예제 Python → HIR → MIR → LLVM

이 예는 V160의 기본 **Native** 모드에서 `n`의 런타임 범위를 i64로 받고 합을 checked 계산한다. Python Subset에서 같은 구조를 쓸 때는 합의 범위를 증명한 호출만 승인한다. 숨은 `cursor`와 Python 대상 변수 `i`는 다른 정의다. 이 예에서 `i`를 읽는 방식이 고정되어 있으므로 슬롯을 생성할 필요 없이 SSA로 전달할 수 있다.

```python
def add(left: int, right: int) -> int:
    return left + right

def sum_to(n: int) -> int:
    total = 0
    for i in range(n):
        total = add(total, i)
    return total
```

```text
HIR add(left: PyInt, right: PyInt) -> PyInt
  return PyIntAdd(Read(left), Read(right))
HIR sum_to(n: PyInt) -> PyInt
  Bind Local(total) = PyIntLiteral(0)
  For Local(i) in BuiltinRange(Read(n))
    Set Local(total) = Call(ResolveDirect(add), [Read(total), Read(i)])
  Return Read(total)

MIR sum_to(i64 n) -> fallible i64
  entry:            br test(0, 0)
  test(cursor: i64, t: i64):
    c = icmp_slt cursor, n
    if c -> body(cursor, t) else -> done(t)
  body(cursor, t):
    i = BindLocal(i, cursor)
    call_try add(t, i) -> next(cursor, result), fail(code, site)
  next(cursor, t2):
    cursor2 = add_exact cursor, 1, fact #17
    br test(cursor2, t2)
  done(t):          return_ok t
  fail(code, site): return_error code, site

MIR add(i64 left, i64 right) -> fallible i64
  entry: checked sadd_i64(left, right) -> ok(sum), err(NativeIntegerRange, site)
  ok(sum): return_ok sum
  err(code, site): return_error code, site
```

LLVM는 `test`의 `cursor`, `t`를 PHI로 만든다. `add` 내부의 checked 연산은 `llvm.sadd.with.overflow.i64`로 생성되고 실패 엣지에서 범위 오류를 전파한다. `fact #17`은 cursor가 0으로 시작하고 1씩 증가하며 `cursor < n`인 성공 경로에서 `cursor + 1 <= MAX_I64`임을 확인한 근거 ID다. 몸체에서 `i`를 덮어써도 `next`의 cursor와 근거에는 영향이 없다. 오류 가능 호출은 `05-native-abi-runtime.md`의 `{value, status, site}` 후보를 사용하고 성공 엣지에서만 payload를 읽는다.

## 최적화 패스와 안전한 확장

| 분석 또는 패스 | 입력 → 결과 | 소비자와 무효화 조건 |
| --- | --- | --- |
| Type Analysis | HIR 바인딩·대입·서명 → 정확한 의미 타입과 불명확한 합류 | 표현과 호출 서명. 바인딩, 대입 또는 호출 시그니처 변경 시 재계산한다. |
| Range Analysis | 타입, SSA, CFG, checked 성공 조건 → 구간과 연산·엣지별 증명 | 좁힘·검사 제거. 값 정의·분기·루프·효과가 달라지면 관련 증명이 무효다. |
| Call Graph Analysis | 해결된 이름과 스코프 → 직접 타깃, 호출자 집합, 미지 타깃 | 함수 요약 전파, 서명·링크. 바인딩/서명과 호출 엣지 변경은 호출자 요약까지 무효화한다. |
| Effect Analysis | 연산·호출, 분석된 타깃 → 읽기·쓰기·실패·할당·캡처·동적 효과 | 가드의 유효 범위, escape, DCE. 새 호출·쓰기·오류 엣지는 모듈 간 관련 요약을 갱신한다. |
| Alias Analysis | place 출처, 이동과 복사, 호출 인자 → must/may-alias 또는 proven-disjoint | 필드 접근, 스택 재사용, 포인터 속성. 주소·함수 인자·쓰기가 바뀌면 다시 분석한다. |
| Escape Analysis | alias와 효과, 반환·캡처·저장 위치 → local, borrowed, escaped, unknown | 스택/SSA/구체화 결정. 반환·캡처·수입된 호출 조건이 변하면 재분류한다. |
| Lifetime Analysis | CFG·정의/사용·alias·소유 연산 → value liveness, place 및 root의 유효 구간 | 재할당, 루프 재사용과 cleanup. 블록·사용·move/release·오류 엣지 변경은 재분석 대상이다. |
| Scalar Replacement | layout과 비탈출·비관찰 근거 → aggregate 대신 필드 SSA와 필요한 store | 함수 간 직접 전달과 다음 최적화. 바꾼 use·place·CFG의 사실은 갱신한다. |
| Allocation Elimination | 수명·별칭·효과·동일성 분석 → 제거 가능한 생성·구체화 또는 스택 저장 | 힙·root·프레임의 감소. 할당의 관찰 또는 실패 의미가 남으면 유지한다. |
| Dead Code Elimination | SSA liveness와 효과·오류·cleanup → 관찰되지 않는 계산 제거 | 작은 MIR. 블록과 use 제거 후 우세, 수명, 서비스 필요성을 갱신한다. |

기본 실행 순서는 `HIR/이름/타입 → 호출 그래프와 효과 → HIR의 범위·레이아웃 후보 → 물리 MIR → 구조 검증 → CFG/SSA·범위 분석 → alias/escape/lifetime → 상수·필드 분해·할당 제거 → 효과 보존 DCE와 CFG 단순화 → 무효 사실 재계산 → 최종 검증 → LLVM`이다. 주소가 불명확해지는 패스는 보수적으로 기존 표현을 유지한다. 최적화는 필요한 사실을 조회하는 분석 인터페이스를 사용하며, 각 분석을 추가할 때 LLVM Lowering이나 HIR 스키마 전체를 다시 정의할 필요가 없다.

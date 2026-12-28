# 05. Native ABI와 런타임

**상태: R05 반영, 재리뷰 대기.** 내부 호출, Linux 진입 ABI, 버전 지정 호환 C ABI를 분리한다. 객체의 동일성, 토큰과 root의 소유권, 패닉 시 종료를 각자 계약으로 정의한다.

## 내부 호출과 프로그램 진입

| 경계 | 제안된 계약 |
| --- | --- |
| 순수 내부 호출 | 확정된 함수 주소와 구체적인 `i64`, `double`, `i1` 인자를 사용한다. 무오류 함수는 스칼라 또는 unit 값을 직접 반환한다. 승인된 스칼라 tuple은 필드 단위로 넘길 수 있다. 가변 레코드 인자는 비배타적 place 포인터이며 인자 간 별칭을 허용한다. |
| 실패 가능 내부 호출 | V160 후보는 `{value, i32 status, i32 site}`다. `status == 0`이면 값이 유효하다. 실패일 때 payload는 결정 값으로 채우되 호출자가 관찰하지 않는다. unit은 payload를 생략한다. 오류 엣지에서 할당·루트 cleanup을 완료한 뒤 전파한다. |
| 모듈 간 | 같은 빌드의 타깃·ABI 및 서명 지문이 일치해야 한다. 성능을 위한 임의 `fastcc`를 외부 C 내보내기에 사용하지 않는다. 첫 V160 검증은 native unit 내부의 직접 호출을 기준으로 하고 여러 모듈의 object 링크를 위한 지문을 설계한다. |
| Linux 실행 파일 진입 | 시스템 C ABI의 `main`과 시스템 시작 코드를 사용한다. 언어 네이티브 코드는 내부 규약으로 진입하고, 기본 I/O는 검증된 최소 시스템 함수 경유로 구현할 수 있다. 순수 프로그램은 호환 런타임을 링크하거나 초기화할 이유가 없다. |
| 범용 외부 함수 | 서명·부작용이 승인된 소수의 도구 및 브리지 호출부터 지원한다. 임의 외부 aggregate 반환, 가변 인자, 외부 스레드, 예외 스택 풀기는 후속 검증 대상으로 둔다. |

내부 `{value, status, site}`는 컴파일러가 만드는 타입의 필드 표현이다. 운영체제 C ABI의 구조체 분류를 대신하지 않는다. 공개 경계에는 고정 폭 스칼라와 out-pointer를 사용해 플랫폼 간 차이를 제어한다. 구조체를 값으로 교환하는 공개 ABI는 C 컴파일러 대조로 배치와 호출을 증명한 이후 추가한다.

## 호환 브리지 C 계약 후보

```c
#include <stdint.h>

typedef struct PyrContext PyrContext;

typedef struct PyrHandle {
    uint64_t context_id;
    uint64_t token;
} PyrHandle;

typedef uint32_t PyrStatus;
#define PYR_V1_OK               UINT32_C(0)
#define PYR_V1_BAD_ARGUMENT     UINT32_C(1)
#define PYR_V1_WRONG_CONTEXT    UINT32_C(2)
#define PYR_V1_STALE_HANDLE     UINT32_C(3)
#define PYR_V1_INCORRECT_TYPE   UINT32_C(4)
#define PYR_V1_OUT_OF_RANGE     UINT32_C(5)
#define PYR_V1_WRONG_THREAD     UINT32_C(6)
#define PYR_V1_BUSY             UINT32_C(7)
#define PYR_V1_RUNTIME_ERROR    UINT32_C(8)
#define PYR_V1_EXHAUSTED        UINT32_C(9)

uint32_t pyr_v1_abi_version(void);
PyrStatus pyr_v1_open(PyrContext **out);
PyrStatus pyr_v1_box_i64(PyrContext *ctx, int64_t value, PyrHandle *out);
PyrStatus pyr_v1_unbox_i64(PyrContext *ctx, const PyrHandle *handle, int64_t *out);
PyrStatus pyr_v1_release(PyrContext *ctx, const PyrHandle *handle);
PyrStatus pyr_v1_close(PyrContext **ctx);
```

`pyr_v1_`는 ABI major를 나타낸다. 상태 코드는 `uint32_t` 상수다. C enum 크기, Rust `Result`, trait object, 참조 카운터와 기본 Rust ABI를 공개하지 않는다. Bookworm x86-64에서 위 헤더를 컴파일한 C `static_assert`로 상태 4 B, 핸들 16 B, 정렬 8 B, 오프셋 0/8 B를 확인했다. 실제 브리지에서는 Rust `size_of`/`align_of` 및 LLVM 타깃 레이아웃과도 대조한다. `PyrHandle`의 인자와 반환은 포인터로 전달한다.

### 객체, 토큰 및 root의 소유권

| 개념 | 계약 |
| --- | --- |
| Python 객체 동일성 | 기존 `Heap`의 실제 객체를 기준으로 한다. 같은 객체를 두 root가 보호할 수 있다. scalar round trip은 값에 대한 검증이며 정수의 Python 객체 동일성 계약을 추가하지 않는다. |
| 토큰 동일성 | `(context_id, token)`이 레지스트리 항목 하나를 식별한다. 토큰 비교로 Python의 `is`를 구현하지 않는다. |
| 핸들 소유권 | 각 공개 소유 토큰은 정확히 한 항목과 하나의 `RootGuard`에 대한 해제 의무를 가진다. MIR의 선형 자원 추적 대상이다. |

- **복사·이동.** 토큰의 바이트 복사는 조회용 이름을 복사하는 행위다. 해제 의무를 복제하지 않는다. `move`는 원래 소유자를 무효화하고 피호출자나 결과로 해제 의무를 넘긴다. 공개 ABI에서 `box_i64`만 성공할 때 새 소유권을 반환하고 `release`는 성공할 때 소유권을 소비한다. 상태 실패에서 호출 전의 소유권이 유지된다.
- **대여.** `unbox_i64`는 호출 동안 소유 핸들을 빌린다. 대여는 해당 owner thread·컨텍스트·호출에 한정된다. 소유 root를 대여 중 해제하거나 외부 콜백·`await`·재진입으로 대여를 넘길 수 없다. MIR은 소유 호출과 대여 호출을 서명으로 구분한다.
- **추가 소유권.** V160은 독립적인 소유 핸들을 복제하는 `retain`을 제공하지 않는다. 이를 요구하는 경계는 컴파일 진단이다. 확장 후보인 `retain`은 성공 시 **별도 토큰과 별도 root**를 생성하되 같은 Python 객체를 가리킨다. 새 token 해제는 이전 token의 권리에 영향을 주지 않는다.
- **구체화.** 기존 호환 객체를 다시 볼 때 같은 객체를 보호하는 root로 연결한다. 향후 네이티브 객체의 구체화는 컨텍스트 내부 원본 객체 ID와 대표 호환 객체의 매핑을 검증해야 한다. 반복 구체화가 동일한 객체를 복제하거나 호환 객체의 mutation을 잃으면 안 된다. V160의 스칼라 box 및 unbox는 이 일반 객체 승격을 보장하는 범위가 아니다.

### 컨텍스트, GC와 실패의 순서

1. `open`은 owner와 재사용하지 않는 프로세스 내 `context_id`를 가진 컨텍스트를 만든다. `Heap` 생성이 성공한 뒤 out에 주소를 기록한다. 브리지는 첫 사용 시 초기화하며 순수 네이티브 프로그램은 `open`을 호출하지 않는다. 토큰은 컨텍스트 내부에서 재사용하지 않는 단조 증가 `u64`다. 새 ID를 발급할 수 없으면 `EXHAUSTED`, 상태 실패에서 기존 컨텍스트·토큰 및 out은 유지된다.
2. 호환 값 생성 → GC 보호 확보 → 토큰 레지스트리 게시 → caller out 기록 순서다. `Heap`의 객체를 등록할 때 root 등록 전에는 GC 세이프포인트와 콜백을 실행하지 않는다. 생성을 마쳤으나 게시에 실패하면 임시 root와 소유 자원을 정리한다. `RootGuard`가 살아 있는 동안 소유 `Heap`을 해제하지 않는다.
3. `release`는 owner·컨텍스트·토큰과 활성 대여를 검사하고 root 해제 성공을 확인한다. 성공 뒤 레지스트리 항목을 폐기한다. 예약 단계가 실패하면 토큰을 소모하지 않는다. `close`는 살아 있는 토큰·활성 대여가 있으면 `BUSY`다. 정상 종료와 오류 종료에서 호출자가 토큰을 역순으로 정리한 뒤 관리 상태와 `Heap`, 컨텍스트를 해제한다. `close` 성공에서만 caller의 포인터를 null로 기록한다.
4. 다른 스레드는 mutable heap 접근 이전에 불변 owner 헤더를 비교하여 `WRONG_THREAD`로 종료한다. 헤더에는 변경되지 않는 owner·컨텍스트 ID와 payload 위치를 둔다. mutable heap과 레지스트리의 접근은 분리된 payload에 owner 확인 뒤에만 허용한다. 컨텍스트 전체에 대한 `&mut`와 다른 스레드의 헤더 읽기가 겹치지 않도록 한다. 다른 컨텍스트의 토큰은 `WRONG_CONTEXT`, 해제된 토큰은 `STALE_HANDLE`이다. caller는 포인터의 수명, 정렬, 접근 가능성, out 주소와 내부 저장소의 겹침 금지, 모든 호출과 동시 종료의 배제를 보장한다. 위조되거나 해제된 raw 주소의 유효성을 판별한다는 계약은 없다.
5. 일반 상태 오류로 종료한 호출은 논리 상태를 유지하고 유효 컨텍스트를 다시 사용할 수 있다. **예상 밖 Rust panic은 프로세스 종료**가 V160 정책이다. 브리지 사전 빌드는 `panic=abort`를 선택하고, 공개 진입점은 `extern "C"`이며 unwind를 ABI 밖으로 허용하지 않는다. `catch_unwind`를 복구 수단으로 사용하지 않는다. abort 뒤 컨텍스트 재사용, root의 정상 cleanup, 상태 코드 반환은 보장 범위에 없다. OOM abort도 같은 범주다.

### 오류, 정리와 GC

- 상태 0에서만 out slot이 갱신된다. 일반 실패는 출력을 유지하고 public ABI로 예외 객체나 내부 주소를 노출하지 않는다. MIR은 `SiteId`로 Python 오류, Native 모드의 `NativeIntegerRange` 및 브리지 계약 오류를 구분한다. `PYR_V1_OUT_OF_RANGE`는 브리지의 변환 결과 상태이며 그 자체로 Python `OverflowError`가 아니다.
- 객체를 추가하는 후속 브리지에서는 새 객체의 보호가 확정되기 전 세이프포인트나 콜백을 실행하지 않는다. `web-compat-runtime/src/heap.rs:1939`의 `Heap::root` 및 `heap.rs:1008`의 `RootGuard::get`을 기존 의미를 유지하는 기준으로 사용한다. 내부 테스트는 실제 `Heap::list`로 만든 객체를 같은 레지스트리에 등록해 수집 전후 생존 및 릴리스를 검사한다. `unbox_i64`의 타입 오류에는 이 리스트의 토큰을, 범위 오류에는 실제 `i64` 범위 밖의 `BigInt` 루트 토큰을 주입한다. 이 검증에 필요한 조작은 테스트 도구 안에 둔다.
- 브리지가 소유한 메모리는 브리지가 해제한다. V160 C ABI는 호출자와 런타임 사이에 `String`, `Vec`, 임의 allocator 포인터를 교환하지 않는다. pending exception, cause/traceback 및 사용자 콜백은 이후 버전에서 생명주기와 함께 설계한다.

## 대안 및 채택 기준

| 대안 | 장점 | 부담 |
| --- | --- | --- |
| 기존 Rust `Value`/`RootGuard`와 Rust ABI 직접 호출 | 현재 코드의 호출 구조를 쉽게 연결 | 레이아웃·rustc 버전이 ABI로 노출된다. 값과 root 비용이 신규 코드에 전파된다. |
| 공개 C ABI로 객체 참조 및 결과를 구조체 값으로 전달 | 수가 적고 안정화되면 경량화 가능 | 타깃별 레지스터·스택 분류와 값 크기 검증을 각각 요구한다. |
| 버전 지정 C ABI와 out-pointer, 단순 token | 언어 런타임 내부 레이아웃에 독립적이고 오류 시 초기화 여부를 분명하게 할 수 있다. | 호출 경계에 token 검증과 레지스트리 비용이 있다. 경계 횟수를 분석으로 줄여야 한다. V160 권고다. |

## 선택적 서비스 연결

`RuntimeRequirement`는 서비스 ID와 ABI 버전의 집합이다. V160이 이해하는 선택 서비스는 `CompatBridge@1` 한 가지이며, 순수 경로 집합은 비어 있다. 실제 import와 표현의 도달 가능성을 보고 서비스를 선택하고 승인된 라이브러리 경로 및 해시와 연결한다. 후속 `BigInt` 수치 연산, 별도 allocator, 비동기 실행기는 독립 서비스 ID와 버전으로 추가할 수 있다. 특정 서비스의 의존성은 매니페스트에 명시하며 전체 호환 런타임을 암묵적으로 끌어오지 않는다. libc/CRT는 플랫폼 의존성으로 따로 기록한다.

실제 연동은 검증된 테스트용 MIR에서 `RuntimeRequirement`와 C ABI 호출을 구성하고 제품 LLVM 경로가 만든 오브젝트를 기존 런타임 아카이브에 링크해 입증한다. C와 Rust의 크기·정렬, `box → unbox → release → close`, 일반 실패 이후 재사용, 잘못된 토큰·복수 컨텍스트·다른 스레드·GC 압력 및 패닉의 격리 프로세스 종료가 합격 조건이다. 이 테스트는 V160 언어에 임의의 Python FFI 표현을 추가하는 근거로 사용하지 않는다. 점검 중 별도의 C ABI 실험은 대역 Rust 아카이브와 LLVM 오브젝트의 링크 및 호출을 입증했다. FFI 종료 정책은 The Rustonomicon의 `FFI and unwinding`을 기준으로 검토했다.

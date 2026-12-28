# V159 객체 표현, 초기화와 GC

## 객체의 물리 레이아웃

실제 V159 런타임을 `rustc -Zprint-type-sizes`로 계측했다. 아래 핵심 레이아웃은 Windows x86-64 GNU와 Linux x86-64 GNU Release에서 모두 확인됐다. `target/architecture-review-v159/layout-windows.log`, `target/architecture-review-v159/linux-layout/layout-linux.log`에 variant와 필드 단위 출력이 있다.

| 구성 요소 | 크기 | 정렬 | 실제 저장 내용 |
| --- | ---: | ---: | --- |
| `Value` | 40 B | 8 B | 1 B 태그. `Int(BigInt)`과 `Object(ObjectHandle)`가 각각 32 B 페이로드여서 폭이 결정된다. `f64` 8 B와 `bool` 1 B는 인라인이고 전체 `Value`는 같은 폭을 사용한다. |
| `ObjectHandle` | 32 B | 8 B | 스레드 소유자, 힙 ID, 논리 슬롯, 세대 번호 각 8 B. |
| `Object` | 400 B | 8 B | `Generator` 400 B, `Coroutine` 368 B, `AsyncGenerator` 360 B. 같은 슬롯에 `Dict` 224 B, `Instance` 144 B, `List` 128 B variant도 저장한다. |
| `Slot` | 424 B | 8 B | 인라인 `Option<Object>` 400 B, 논리 인덱스·세대·동일성 앵커 포인터 각 8 B. GC marks 및 논리 인덱스 배열은 별도다. |
| `FunctionObject` | 840 B | 8 B | 슬롯 통계와 별도의 페이로드 비용이 있는 대표 객체. |
| `Dictionary` | 216 B | 8 B | 순서를 보존하는 호환 저장소와 색인, 키·값 및 별도 버퍼 비용이 따른다. |
| `Frame` | 344 B | 8 B | 호출 대상, 모듈/빌트인, 소스, 구체화된 프레임 핸들, 보호 값 `Vec`와 요청 계측 상태. `Vec` 버퍼는 별도다. |
| `BoundCall` | 72 B | 8 B | 인자 바인딩 메타데이터. 이 크기에 인자 버퍼와 값 비용은 포함되지 않는다. |
| `Arena` / `Heap` / `State` | 56 / 8 / 1,448 B | 8 B | `Heap`은 공유 상태 핸들이고 `State`와 배열·인덱스·캐시는 별도 메모리를 쓴다. |

`web-compat-runtime/src/value.rs:8`, `web-compat-runtime/src/value.rs:32`, `web-compat-runtime/src/heap.rs:188`, `web-compat-runtime/src/heap.rs:739`, `web-compat-runtime/src/heap/arena.rs:7`.

문자열과 바이트는 `Rc` 페이로드로 공유한다. 복사 시 문자열 바이트 전체를 복사하지 않는 경우에도 참조 카운팅 비용이 있다. 문자열 인터닝은 약한 참조 기반이며 모든 문자열의 단일화 정책은 아니다. 호환 정수의 `BigInt` 페이로드는 인라인 레코드이고 숫자의 자릿수 저장은 별도다. 리스트와 딕셔너리의 저장 버퍼, 클래스/인스턴스 필드 저장소, 코드·모듈·타입 캐시는 열거형 크기에 포함되지 않는다.

## FastAPI 초기화와 요청 단계의 메모리

Linux 새 서버 시작, 첫 요청과 GC, 정상 POST 부하 후 유휴 시점의 스냅샷이다. RSS와 allocator의 예약량은 회계 기준이 겹치므로 합산하지 않는다.

| 지표 | V158 | V159 |
| --- | ---: | ---: |
| 준비 직후 RSS | 1,207.1 MiB | 1,148.1 MiB |
| 첫 GC 이후 RSS | 1,229.2 MiB | 793.5 MiB |
| 정상 POST 테스트 후 유휴 RSS | 1,211.6 MiB | 799.3 MiB |
| V159 정상 부하 뒤 익명 / 파일 RSS | — | 514.7 / 284.6 MiB |
| 첫 GC 후 살아 있는 객체 | 110,411개 | 110,391개 |
| 첫 GC 후 슬롯 배열 용량 | 약 832 MiB | 89.27 MiB |
| V159 첫 GC 후 실제 사용 슬롯 바이트 | — | 44.64 MiB |
| V159 첫 GC 후 논리 인덱스 / 여유 인덱스 용량 | — | 16 / 8 MiB |
| V159 첫 GC 후 glibc 일반 영역 / mmap 영역 | — | 391.96 / 116.98 MiB |
| V159 첫 GC 후 glibc 일반 in-use / free chunks / top releasable | — | 71.97 / 319.99 / 2.44 MiB |
| V159 메인 스택 VMA 크기 (`VmStk`) | — | 8.95 MiB |

근거는 `target/runtime-v159/baseline-lifetime/results.json`, `target/runtime-v159/changed-lifetime/results.json`, 각 폴더의 `server.log`다. `VmStk`는 메인 스택 매핑 지표로 모든 스레드의 실제 스택 상주량이나 고수위는 아니다. 일반 allocator 무료 청크가 free라는 사실만으로 같은 양의 RSS가 즉시 반환 가능하다고 계산할 수 없다. allocator 캐시, 페이지 단편화, 힙 바깥 Rust 할당을 분리하려면 페이지 매핑 또는 할당 스택 계측이 추가로 필요하다.

V159가 ready에 도달할 때 슬롯에 나타난 1,083,353개 중 상위 종류는 `Tuple` 292,512개, `LocalsStorage` 177,196개, `Function` 151,269개, `BoundMethod` 83,027개, `MethodWrapper` 62,563개, `Dict` 55,019개다. V158 ready의 1,260,549개와 비교하면 `Dict`는 232,215개에서 줄었다. ready와 첫 GC의 카운트 차이는 약 89.8%다. 사이에 첫 요청과 추가 할당이 있으므로 초기화 객체의 정확한 생존율로 해석할 수 없다. ready에 등록된 모듈은 484개, 캐시된 코드 객체는 12,799개다. 어떤 호출 지점이 임시 튜플과 슬롯을 만드는지의 세부 인과는 종류별 카운터만으로 확정할 수 없다.

## GC, 안전성 및 구조 선택

- `Heap::collect`는 루트·프레임·캐시에서 그래프를 방문하고, 약한 참조와 정리 처리 후 `Arena::sweep`이 객체 배열을 압축한다. V159는 논리 슬롯→물리 위치 인덱스를 유지해 핸들 재사용과 물리적 이동을 함께 지원한다. 접근에는 위치 조회와 힙·스레드·세대 확인이 따른다. `web-compat-runtime/src/heap.rs:893`, `web-compat-runtime/src/heap.rs:3486`, `web-compat-runtime/src/heap/arena.rs:39`.
- V159의 별도 정상 POST 계측에서 요청당 GC CPU는 약 10.90 ms로, 마크 약 8.01 ms와 수거 약 2.89 ms다. 할당 약 3,058건, 루트 27,767건, 핸들 검사 약 224,962건이 비용 발생 범위를 보여준다. 이 수치는 계측을 끈 전체 요청 CPU와 동일 표본이 아니다. `target/runtime-v159/request-profile/results.json`.
- `RootGuard`, call-root 슬롯 및 프레임 값 보호가 서로 다른 생존 이유를 표현한다. 스칼라를 빼거나 동일 루트를 합칠 때도 호출, GC, 예외, `await`, 약한 참조 및 finalizer를 가로지르는 실제 생존 조건을 증명해야 한다. `web-compat-runtime/src/heap.rs:1939`, `web-compat-runtime/src/heap.rs:1972`.
- 현재 `RequestRegion`은 요청의 바이트와 문자열용 scratch다. Rust 소유 값과 검증된 대여를 쓰는 구간에서 GC에 들어갈 이유가 없다. 범용 Python 레코드와 컨테이너를 담는 요청 arena, 초기화 영역 분리, 런타임 GC 세대 분리는 현재 요청 처리에서 검증되지 않았다. `web-runtime/src/request_region.rs:5`.
- **우선 검증할 대안**은 큰 variant의 저장을 분리한 작은 호환 슬롯, 정적 구간의 직접 소유 표현, 장수/단기 호환 객체를 구분하는 세대 또는 추적 정책이다. 작은 태그 값과 인라인 소형 정수는 그 다음으로 평가한다. 큰 variant를 모두 박싱하면 시작 RSS가 줄 수 있으나 개별 할당·포인터 추적·단편화는 늘 수 있다. `id`, 약한 참조, finalizer 및 cross-generation edge를 먼저 검증하고 타입별 빈도와 실제 바이트를 비교한다.

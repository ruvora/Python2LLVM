# 컴파일러와 호환 런타임의 기본 연산 비용

`scripts/audit-runtime-costs.py`는 컴파일러, 정적 런타임, 호환 런타임 및 웹·DB 코드에서 전체 복제, 탐색, 속성 조회, GC 보호, 호출과 제어 흐름의 후보 위치를 찾는다. V151에서 Rust 소스 461개를 검사했다. 아래 결과는 관련 호출자를 따라 실제 저장소 접근과 콜백 경계를 확인한 내용이다. 검색 결과의 건수는 런타임 실행 횟수나 복잡도를 뜻하지 않는다.

```powershell
python -I -B scripts/audit-runtime-costs.py --output target/runtime-cost-sites.json
```

## 호환 런타임

| 연산 | 확인한 구현과 복잡도 | 상태 |
|---|---|---|
| 리스트·튜플 순회 | 인덱스가 가리키는 원소 하나를 읽는다. 이전 반복자는 매번 전체 `Value` 벡터를 복제했다. 전체 순회 비용이 O(n²)에서 O(n)으로 바뀐다. 역순 리스트, 템플릿 순회, `**mapping` 키 접근에도 같은 원소 조회를 쓴다. | V151 적용. [반복자](../../../crates/web-compat-runtime/src/iterators.rs), [인자 펼치기](../../../crates/web-compat-runtime/src/expansion.rs) |
| 시퀀스 조회 | 인덱스·길이·참/거짓 조회는 O(1)이며 슬라이스는 선택한 k개를 복제한다. 서브클래스의 `__index__` 호출이 끝난 뒤 현재 길이와 원소를 읽는다. | V151 적용. [인덱스·슬라이스](../../../crates/web-compat-runtime/src/access.rs), [튜플 서브클래스](../../../crates/web-compat-runtime/src/tuple_subclasses.rs) |
| 시퀀스 메서드 | V152의 `count`, `index`, `remove`는 비교할 값을 하나씩 가져온다. `pop()`은 `Vec`에서 직접 제거하고, `insert`, `reverse`, 정수 인덱스 삭제도 제자리에서 실행된다. 끝 원소 제거는 O(1), 중간 제거는 원소 이동 때문에 O(n)이다. | V152 적용. `__eq__`와 `__index__` 호출 중 리스트가 변경될 수 있어서 이 경계에서 저장소 대여를 해제한다. [내장 메서드](../../../crates/web-compat-runtime/src/container_methods/basic.rs) |
| 딕셔너리·집합 순회 | 삽입 일련번호가 연속이면 한 위치를 O(1)에 찾는다. 삭제로 비연속이면 이분 탐색으로 O(log n)에 찾는다. 각 단계는 선택한 키 또는 항목만 복제한다. `dict` 표현도 다음 항목을 직접 가져오므로 이미 저장한 키의 해시를 다시 계산할 필요가 없다. | V151 적용. 크기 변경 실패, 삽입 위치 재사용, 살아 있는 뷰의 동작을 검사했다. [커서](../../../crates/web-compat-runtime/src/heap/dictionary_views.rs), [표현](../../../crates/web-compat-runtime/src/ops.rs) |
| 딕셔너리·집합 조회와 변경 | V152는 일정 크기부터 정수·불리언·실수·문자열·바이트 등 기본 키에 해시 인덱스를 쓴다. `True`, `1`, `1.0`과 부호가 다른 0은 각각 같은 키로 정규화된다. 삽입 순서는 기존 벡터에 유지하고, 중간 삭제 시 이동한 위치를 갱신한다. | 기본 키 조회는 평균 O(1)이다. 복합 키와 사용자 콜백을 실행하는 경로는 별도다. 일반 사용자 인스턴스를 딕셔너리 키에 넣을 때 `__hash__`가 호출되지 않는 기존 호환성 갭도 확인했다. [키 저장소](../../../crates/web-compat-runtime/src/heap/structural_keys.rs), [키 변환](../../../crates/web-compat-runtime/src/heap.rs), [집합](../../../crates/web-compat-runtime/src/sets.rs) |
| 문자열·바이트 | Unicode 순회는 UTF-8 바이트 위치를 앞으로 이동한다. 일반 문자열 인덱스는 먼저 전체 문자를 `Vec<char>`에 모은다. 반복 인덱싱의 비용에 전체 문자열 순회와 중간 할당이 포함된다. | ASCII의 고정 폭 인덱스와 일반 Unicode의 문자 위치 조회를 별도로 검증할 수 있다. [Unicode 순회](../../../crates/web-compat-runtime/src/iterators.rs), [문자열 인덱스](../../../crates/web-compat-runtime/src/access.rs) |
| 지역변수·대입·클로저 | 지역 슬롯 번호를 알고 있는 읽기·쓰기는 V150의 인덱스를 쓴다. 호환 값 읽기는 선택한 `Value`를 복제하며 포획된 변수는 공유 Cell을 확인한다. 정확한 bounded 정수의 일부 연산은 슬롯을 빌려 계산한다. | 프레임 관찰이나 재진입이 가능한 경계를 보존해야 한다. [슬롯 선택](../../../crates/compiler/src/compat_codegen/closures.rs), [지역 프레임](../../../crates/web-compat-runtime/src/heap/locals.rs) |
| 호출·참조 보호 | V150은 모든 위치 인자가 채워진 호출에서 인자 값을 이동한다. 호출 디스패치와 `BoundCall` 인자 이름 복제는 남는다. 보호 목록의 중복 검사는 작은 접두부에 한정하므로 큰 가변 인자가 전체 목록 검색으로 O(n²)이 되는 경로는 여기에는 없다. | 디스크립터와 함수 재바인딩이 관찰되는 경계에서 호출 규약을 점검해야 한다. [바인딩](../../../crates/web-compat-runtime/src/heap/functions.rs), [루트 보호](../../../crates/web-compat-runtime/src/heap.rs) |
| 객체 생성·필드 | `__slots__` 필드의 저장소는 인덱스 배열이다. 접근하기 전에 MRO를 받아 복제하고 속성 후보를 검색해 디스크립터를 해석한다. 슬롯 값 반환에서 선택한 값을 임시 `Vec`로 만들어 보호하는 경로도 있다. | 타입, MRO, 디스크립터와 클래스 변경을 검증하는 특화 경로가 필요하다. [속성 조회](../../../crates/web-compat-runtime/src/protocol.rs), [슬롯](../../../crates/web-compat-runtime/src/heap/slots.rs) |
| 예외·비동기 | 내장 반복자의 정상 소진도 StopIteration 객체를 만든 뒤 `for` 어댑터가 소거한다. 사용자 반복자·코루틴은 예외 동일성, 속성 호출과 중단 상태를 보존해야 한다. | 내장 소진 신호를 내부에서 값으로 처리할 수 있는 지점과 사용자 API에서 실제 예외가 필요한 지점을 확인했다. [반복자 소진](../../../crates/web-compat-runtime/src/iterators.rs), [코루틴 재개](../../../crates/web-compat-runtime/src/heap/coroutines.rs) |
| GC·모듈 초기화 | GC는 루트와 프레임 값을 작업 벡터에 복제하고 객체별 `edges()`를 통해 그래프를 탐색한다. 표시 배열의 길이는 힙 슬롯 길이다. 모듈 캐시, 코드 객체, 내장 타입도 루트이므로 요청의 임시 할당이 장수 객체 탐색을 유발할 수 있다. | 초기화·요청·호환 객체의 수명 경계와 장수 객체에서 요청 객체로의 참조를 증명해야 한다. [GC](../../../crates/web-compat-runtime/src/heap.rs), [초기화 계측](../../../crates/web-compat-runtime/src/heap/startup_profile.rs) |

`list.copy`, 순서 변경이 필요한 슬라이스, 사용자 콜백을 건너는 스냅샷은 각각 필요한 수명과 관찰 의미가 있다. 전체 복제 후보를 제거할 때는 현재 원소를 다시 읽어야 하는 동작과 결과가 독립 저장소를 가져야 하는 동작을 유지한다.

### V153 호출과 일반 `for` 문

일반 위치 인자 호출에서 `len`, `abs`, `range`는 컴파일러가 내장 연산 후보로 표시한다. 실행 시 평가된 호출 객체를 최초 등록된 내장 객체의 핸들과 비교한다. 일치하면 리스트·튜플·문자열·바이트 길이, 기본 숫자의 절댓값, 기본 정수 인자의 `range` 생성을 직접 실행한다. `__len__`, `__abs__`, `__index__`, 이름과 내장 매핑 재바인딩은 기존 호출 규약을 따른다. 지역 슬롯 읽기가 이미 프레임에서 값의 수명을 보장하면 같은 값의 독립 루트를 다시 만들지 않는다. [호출 생성](../../../crates/compiler/src/compat_codegen/intrinsics.rs), [내장 연산](../../../crates/web-compat-runtime/src/source_intrinsics.rs)

일반 `for`는 정확한 리스트·튜플의 저장소를 순회하거나 `i64` 범위 커서를 사용한다. 리스트 원소는 매번 현재 저장소에서 선택하므로 반복 중 삽입과 삭제가 반영된다. `iter()`로 얻은 객체, 사용자 반복자 및 `i64` 밖의 범위는 원래 반복자 프로토콜을 따른다. [반복문 생성](../../../crates/compiler/src/compat_codegen/control.rs), [런타임 커서](../../../crates/web-compat-runtime/src/iterators.rs)

Windows에서 CPython 3.14.8과 pyrustc 릴리스의 동일 4,096개 입력을 비교했다. 입력 준비 이후 실행 시간의 9회 중앙값이다.

| 연산 | CPython ms | V152 ms | V153 ms |
|---|---:|---:|---:|
| 리스트 길이 반복 | 0.145 | 29.799 | 3.845 |
| 리스트 인덱스 반복 | 0.120 | 24.880 | 1.699 |
| 리스트 순회 | 0.092 | 2.549 | 0.891 |
| 튜플 순회 | 0.083 | 3.339 | 0.970 |
| 정수 키 딕셔너리 조회 | 0.156 | 26.039 | 4.392 |
| 집합 포함 검사 | 0.176 | 29.333 | 8.026 |
| 리스트 `pop` 반복 | 0.142 | 24.575 | 24.347 |

`range`로 반복하는 케이스에는 루프 개선이 포함된다. V153에서 같은 호출 대상을 별칭으로 호출해 일반 디스패치를 실행하는 대조군과 비교했을 때 `len`은 3.02배, `abs`는 12.34배, `range` 생성은 3.34배 빨랐다. 리스트 길이 반복 4,096회의 루트 등록은 126,976회에서 65,536회로 줄었다.

## 원본 앱의 네이티브 변환

`inspect --compat-native --emit native-plan`은 원본 POST의 반환 레코드와 읽는 필드의 순서를 도출한다. 후보 상태는 `requires-compatibility`다. 현재 생성물에는 `NativeCallFrame`에 이미 바인딩된 값을 넣는 핸들러 투영이 있다. HTTP에서 그 값으로 도달하는 바인딩·검증과 응답 정책을 적용하는 실행 코드는 생성되지 않는다. [컴파일러 계획](../../../crates/compiler/src/native_request_plan.rs)

원본 앱에는 요청 `ContextVar` 설정·복원과 헤더를 추가하는 미들웨어, `Item.strip_name` 입력 검증, `PublicItem.format_price` Decimal 직렬화가 있다. 라우트 순서와 입력 오류의 집계도 응답에 영향을 준다. 초기화 이후 검사한 라우트와 스키마, 콜백, 동적 오버라이드의 수명이 실행 계획의 유효성과 연결돼야 한다. 각 증명이 성립한 요청만 네이티브 실행기에 전달할 수 있다. [원본 앱](../compat/web/apps/fastapi_reference/app.py), [계획 선택 계약](../../../crates/web-runtime/src/request_region.rs)

서버에는 조건을 통과한 계획을 ASGI 객체 생성 전에 선택하는 진입점이 있다. 일반 컴파일 서버의 `serve` 호출은 원본 경로를 선택한다. 프레임워크 전체 우회에 앞서, 앱 초기화로 결정되는 라우팅·미들웨어·스키마·예외 처리 계획의 증거를 컴파일러 산출물과 연결하는 작업이 남아 있다. [서버 진입점](../../../crates/web-compat-server/src/server.rs)

V153의 `native-plan` 출력에는 단계별 상태가 추가됐다. 원본 POST의 `request_binding`은 입력 슬롯 6개와 고정 배치가 증명되지 않은 필드 접근 4개를 보고한다. 일반 생성 MIR의 `create_item`은 여전히 `Heap`을 받아 동적 속성을 5회 읽고 딕셔너리를 만든다. 4개 슬롯의 필드 접근 중 하나인 `item.details.labels`가 속성을 두 번 읽는다. 미들웨어는 `call_next` 앞뒤의 `ContextVar` 변경 및 정리를 포함한 코루틴으로 생성된다. `PublicItem`의 응답 필터링과 `format_price` 호출, 입력 실패 시 422 응답 집계도 네이티브 코드로 생성되지 않는다. 이 경로의 자동 변환에는 확정 타입에 기반한 입력 바인딩과 필드 표현, 미들웨어·콜백의 중단 및 정리 의미, 응답 계획 생성, 초기화 후 등록을 확인하는 서버 연결이 필요하다. [계획 생성](../../../crates/compiler/src/native_request_plan.rs), [원본 POST](../compat/web/apps/fastapi_reference/app.py)

로컬 Linux의 CPython 없는 V153 컨테이너에서 원본 FastAPI가 반환한 TCP 응답 8개가 CPython 3.14.8 기준과 일치했다. 서버 CPU 1개, 초당 요청 8개, 케이스별 64건, 버전별 2회로 교차 실행했다. 정상 POST CPU는 48.60 → 48.40ms/요청, 422 CPU는 66.36 → 66.19ms/요청이었다. 각 실행의 최대 RSS 중앙값은 1,256.2 → 1,234.0MiB였다. 서버의 CPU 차이는 반복 측정의 편차에 들어간다.

## 빌드 비용

V151 원본 FastAPI 이미지의 빌더 단계는 약 502초였다. 기존 Cargo 캐시를 사용한 컴파일러·런타임 릴리스 빌드에 약 172초, 앱의 48개 모듈 배치에 약 316초, 이미지 내보내기에 별도로 약 39초가 걸렸다. 소스 파싱은 약 2.7초였다. 의존성도 새로 빌드하는 전체 Cargo 콜드 실험은 별도 과제로 남아 있다.

프로젝트 그래프에는 436개 항목이 있었다. 소스 모듈 384개를 8개씩 묶어 48개의 독립 Rust 라이브러리 크레이트로 만들고, 진입점에서 아카이브를 한 번 링크했다. Python 파싱은 전체에서 한 번 수행했다. 각 배치는 공통 런타임을 `--extern`으로 참조했다. 런타임 Cargo 빌드를 48번 수행하지는 않지만, rustc의 크레이트별 분석·타입 검사·MIR 검사와 제네릭 특수화는 수행된다. 로그에는 공통 의존성 메타데이터 비용만 분리할 수 있는 계측이 없다. [배치 드라이버](../../../crates/compiler/src/backend/compat_batches.rs)

| 배치 구간 | 약 초 |
|---|---:|
| rustc 프런트엔드·검사·메타데이터 | 172.34 |
| 코드 생성과 대기 | 117.97 |
| Rust AST 주입 | 2.72 |
| 배치 아카이브 링크 | 1.74 |
| 아카이브 SHA-256 | 0.55 |
| 나머지·미계측 | 20.68 |

### 같은 384개 모듈을 사용한 V153 배치 실험

Linux amd64 컨테이너에서 V152 릴리스 컴파일러와 모듈 소스의 해시를 고정했다. 생성 코드 최적화는 모두 기본값이다. 각 컨테이너는 CPU 3개와 스왑 없는 메모리 12GiB에서 앱 산출물을 새로 만들었다. 측정에는 모듈과 최종 진입점의 분석·코드 생성·링크가 포함된다. Cargo 도구 체인 준비와 이미지 내보내기는 계측 구간 밖이다. CPU 시간은 사용자와 커널 CPU 시간의 합계이며, 최대 RSS는 `wait4`가 보고한 값이다. 각 조건에서 1회 실행했다.

| 크레이트당 모듈 | 모듈 크레이트 수 | 경과 초 | CPU 초 | 최대 RSS GiB | ELF MiB | `.text` MiB |
|---:|---:|---:|---:|---:|---:|---:|
| 8 | 48 | 325.8 | 622.3 | 2.17 | 666.3 | 594.8 |
| 16 | 24 | 329.2 | 676.2 | 2.87 | 663.2 | 593.9 |
| 32 | 12 | 307.4 | 641.6 | 4.03 | 661.4 | 593.4 |
| 64 | 6 | 314.5 | 653.0 | 5.36 | 660.4 | 593.1 |
| 384 | 1 | 138.0까지 | 232.3까지 | 12.02 | — | — |

384개를 묶으면 타입 검사만 63.8초가 걸렸고 이후 cgroup OOM으로 종료됐다. 성공한 조건에서 32개 묶음의 경과 시간이 가장 짧았고, 8개 묶음이 CPU와 RSS를 가장 적게 사용했다. 8개에서 32개로 바꿀 때 모듈 크레이트 수는 48개에서 12개로 줄었지만 MIR 검사 시간은 85.7초에서 88.7초로 늘었다. 전체 경과 시간은 5.6% 감소했고 최대 RSS는 86% 증가했다. 이 결과로 공통 기본값을 바꾸지는 않았다. FastAPI 런타임 비교는 두 버전 모두 기존 8개 묶음을 사용한다.

타입 검사는 약 48.56초, MIR 검사는 약 86.74초로 프런트엔드 합계에 포함된다. LLVM 패스는 코드 생성과 일부 겹치므로 별도로 더하지 않았다. 약 1.01GB의 아카이브를 만들었고 최종 ELF 링크는 1.87초, 이미지 단계의 ELF 복사는 1.5초였다. 배치 내부의 쓰기·복사만 따로 잰 수치는 없다. [로그 분석기](../scripts/analyze-compat-batches.py)

## 재현

기존과 수정 바이너리는 같은 `benchmarks/container_scaling.py`를 `--compat-native -O`로 빌드한다. 측정은 프로세스 내 입력 생성 이후부터 체크섬 계산 종료까지다. `--profiled`는 별도 바이너리에서 선택 복제와 전체 스냅샷 복제를 기록한다. 프로파일 차이는 최대 입력과 빈 입력의 총계 차이이므로 입력 준비에서 부수적으로 선택한 값도 포함할 수 있다.

릴리스 비교에는 `cargo build --release`로 컴파일러와 호환 런타임을 함께 빌드한다. `--methods`는 `benchmarks/container_methods.py`로 빌드한 바이너리를 받아 원소·길이 조회, 리스트 메서드와 정수 키 조회를 측정한다. `cargo run --release -p pyrustc-web-compat-runtime --example operation_costs`는 원소 조회, 길이 조회, 이름 조회, 루트 등록과 내장 호출을 각각 한 스레드에서 반복한다. 독립 호출의 CPU 수치는 생성된 프로그램에서 실행되는 전체 루프의 exclusive 프로파일로 합산할 수 없다.

```powershell
python -I -B scripts/benchmark-container-scaling.py --before target/v150.exe --after target/v151.exe --output target/container-scaling.json
```

# Python 문법을 사용하는 rustc 기반 컴파일러의 통합 구현 계획

## 1. 전체 개발 과제와 완료 범위

타입을 명시한 Python 문법의 프로그램을 자체 프론트엔드로 분석하고, rustc 내부 컴파일 과정을 통해 네이티브 실행 파일로 만든다. 개발자가 Python 코드에 Rust의 소유권·수명 표기를 직접 작성하지 않아도 컴파일러가 메모리 표현과 수명을 결정한다. 실행 속도와 메모리 효율을 우선하며 컴파일 시간 증가를 허용한다.

이 문서의 작업 W00부터 W14까지를 하나의 개발 과제로 진행한다. 중간 예제와 v0.1은 전체 경로가 동작하는지 확인하는 점검 지점이다. 전체 완료는 자료형, 객체, 예외, 고급 제어 흐름, 동시성, 최적화, 라이브러리 확장, 배포의 검증까지 포함한다.

구현을 진행 중이다. Rust nightly-2026-12-03의 GNU 호스트와 LLVM 도구를 설치했고 자체 파서·타입 검사·메모리상의 Rust AST 연결로 Windows 실행 파일을 생성한다. 작업별 전체 완료 판정과 아직 남은 기능은 11절에서 추적한다.

요구사항의 근거는 공유 대화의 질문 13개와 답변 13개다. 초반의 폭넓은 Python 호환성 구상은 후반에 타입·정수·동적 기능의 제약과 구현 우선순위로 구체화됐다. 기능을 배치한 순서와 아래의 구체적인 구현 전략은 이번 계획의 제안이다. [공유 대화](https://chatgpt.com/share/6b1aaf6b-4c24-83ec-83c1-8f50b529762e)

## 2. 사용자 방향과 이번 구현 제안

| 구분 | 내용 |
|---|---|
| 사용자 방향 | Python 문법을 최대한 유지하고 변수·매개변수·반환값의 타입을 명시한다. |
| 사용자 방향 | 중간 .rs 파일 생성 단계를 생략하고 rustc 내부 컴파일 과정을 재사용한다. |
| 사용자 방향 | 객체 공유·소유권·수명은 컴파일러가 자동 분석한다. |
| 사용자 방향 | 컴파일 시간보다 실행 시간과 메모리 효율을 우선한다. |
| 사용자 방향 | 타입 기반 웹 서버의 성능 목표는 같은 요청을 처리하는 직접 작성 Rust 서버 수준이다. |
| 사용자 방향 | Rust로 표현 가능한 동적 기능과 구현 방향이 명확한 기능은 최종 지원 범위에 포함한다. |
| 사용자 방향 | 기본 기능 이후에 기존 Python 라이브러리 호환과 Rust 라이브러리 확장을 개발한다. |
| 후반 설계 방향 | 정수를 고정 폭으로 제한한다. 타입 범위를 벗어난 변경, 실행 중 속성 추가·삭제, 함수 재정의, Any, eval·exec는 제한한다. |
| 후반 설계 목표 | 기본 실행 파일은 CPython 설치 없이 실행한다. 필요한 자체 런타임은 함께 빌드한다. |
| 이번 제안 | 구현 언어는 Rust로 하고 첫 대상은 Windows x86_64 MSVC로 잡는다. |
| 이번 제안 | 첫 rustc 연결점은 메모리상의 Rust AST로 잡고 자체 의미 분석 표현을 거쳐 생성한다. |
| 이번 제안 | 정수는 signed i64, 실수는 f64로 한다. 넘침은 포착 가능한 언어 오류로 처리하는 기본안을 검증한다. |
| 이번 제안 | Python 파서는 기존 Rust 라이브러리를 재사용한다. 후보는 rustpython-parser이며 문법 지원과 위치 정보를 검증한 뒤 버전을 고정한다. |
| 열린 결정 | 순환 참조의 회수, 동적 모듈 로딩, 세부 문법 기준 버전, 상속 세부 규칙, 외부 패키지 호환 범위는 W00과 담당 작업에서 결정한다. |

원 대화에서 요구한 것은 중간 .rs 파일 생성 생략이다. 직접 AST 노드를 만드는 방식을 이번 구현 전략으로 선택한다. 앞선 계획에 추가했던 모든 생성 Rust 소스 문자열의 금지라는 조건은 사용자 요구에서 제거한다. 컴파일러·런타임·Rust 확장 자체는 일반적인 Rust 소스 코드로 개발한다.

웹 성능은 동일한 HTTP 요청, 응답, CPU 쿼터에서 타입 기반 pyrustc와 직접 작성한 Rust를 비교한다. 같은 SDK를 사용하는 Rust 서버를 함께 측정해 컴파일된 핸들러 비용과 HTTP 어댑터 비용을 확인한다. 처리량, 꼬리 지연, 요청당 CPU 시간, 최대 RSS를 기록한다. [웹 벤치마크](../experiments/v181-service-benchmarks.md)

## 3. 조사 내용과 기술 선택의 근거

| 조사 내용 | 계획에 반영할 결론 |
|---|---|
| RustPython, py2many, PyO3·maturin | 인터프리터, 소스 변환, 네이티브 확장이라는 접근을 비교했다. 이 프로젝트는 별도 프론트엔드와 rustc 연결을 구현한다. |
| Codon, Nuitka, mypyc | 네이티브 실행과 기존 Python 의미·라이브러리 호환 사이의 설계를 참고한다. 당시 Rextio도 부분 변환 사례로 언급됐다. 이들 프로젝트는 현재 채택한 의존성이 아니다. |
| CPython 처리 과정 | 파싱·AST, 심벌 테이블, 중간 명령·CFG, 코드 객체와 바이트코드, 함수 객체와 실행 프레임의 역할을 비교했다. 타입 주석만으로 값의 실제 타입이나 정수 범위가 보장되지는 않는다. |
| 현대 CPython 최적화 | 바이트코드 특수화와 선택적 JIT도 검토했다. 비교 측정에서는 실제 Python 빌드와 버전을 기록한다. |
| Rust AST·HIR·THIR | 문법, 이름 해결, 문법 단순화, 타입 검사와 암묵적인 참조·호출 동작이 각각 다른 단계에서 정리된다. |
| Rust MIR | 값의 장소, 복사·이동·대여·해제와 제어 흐름을 표현한다. Built·Analysis·Runtime 단계에 따라 요구 조건이 달라진다. |
| LLVM IR | SSA와 phi, load·store, 함수 호출을 비교했다. 값 자체의 덧셈과 Python 객체 API 호출은 같은 LLVM을 거쳐도 실행 비용이 다르다. |
| rustc 문맥 | MIR 본문 외에도 정의 ID, 타입, 함수 시그니처, 제네릭, 레이아웃, 해제와 쿼리 문맥이 필요하다. |
| 자동 메모리 관리 | Python 프론트엔드가 객체 공유와 메모리 표현을 결정하고 rustc가 생성된 타입·대여 관계를 검사한다. |
| Python 의미 차이 | 고정 폭 정수, 음수 바닥 나눗셈, 문자열의 문자 단위 접근, 리스트 별칭, 딕셔너리 순서·해시는 명시적으로 구현해야 한다. |
| Rust 확장 | 데이터 표현·소유권·수명·오류·스레드·호출 규약이 함께 필요하다. 새 정적 타입과 대여 규칙에는 컴파일러의 지원도 필요하다. |

현행 rustc 콜백 문서에는 파싱 후 crate를 가변 참조로 받는 연결점이 있다. 그 시점은 하위 모듈 파싱 전이며, 실제로 필요한 노드·위치·이름 해결 정보는 고정한 툴체인에서 검증한다. 외부 드라이버 개발에는 rustc-dev와 llvm-tools 컴포넌트가 안내돼 있다. [콜백 문서](https://doc.rust-lang.org/beta/nightly-rustc/rustc_driver_impl/trait.Callbacks.html) · [외부 드라이버 가이드](https://rustc-dev-guide.rust-lang.org/rustc-driver/external-rustc-drivers.html)

rustpython-parser는 Python 소스에서 AST와 소스 범위 정보를 얻는 후보로 사용한다. 전체 Python 실행기 채택과 파서 라이브러리 재사용은 독립적인 선택이다. [파서 문서](https://docs.rs/rustpython-parser/latest/rustpython_parser/)

## 4. 전체 구조

```mermaid
flowchart TD
    A["타입을 명시한 Python 프로젝트"] --> B["파싱과 원본 위치"]
    B --> C["모듈·이름·타입·호출 분석"]
    C --> D["자체 타입 표현과 제어 흐름"]
    D --> E["공유·탈출·수명·스레드 분석"]
    E --> F["표현 선택과 제어 흐름 변환"]
    F --> G["메모리상 Rust AST"]
    G --> H["rustc 이름 해결·타입 검사·MIR·대여 검사"]
    H --> I["LLVM 최적화와 링크"]
    R["자체 런타임"] --> G
    S["라이브러리 타입·수명·오류 정보"] --> C
    L["Rust 라이브러리"] --> I
    I --> X["네이티브 실행 파일"]
```

처음에는 실행 가능한 최소 경로를 만들고 같은 구조 안에서 기능을 늘린다. 자체 표현에는 원본 위치, 의미상의 타입, 평가 순서, 호출 효과, 객체 공유와 정리 경로를 보존한다. 예외·yield·await를 추가할 위치를 초기에 정하고 실제 노드는 담당 기능을 구현하면서 늘린다.

개발용 CLI 이름은 pyrustc를 가칭으로 쓴다. 최종 이름은 제품 기능과 독립적이다.

```text
pyrustc check app/main.py
pyrustc build app/main.py -O -o dist/app.exe
pyrustc run app/main.py
pyrustc inspect app/main.py --emit typed-ir
pyrustc inspect app/main.py --emit mir
```

inspect는 분석 결과와 원본 위치를 확인하는 개발 도구다. 구현 초기에 check·build·run을 연결하고 나머지는 분석과 최적화 검증에 필요할 때 추가한다.

| 코드 영역 | 책임 |
|---|---|
| compiler의 입력·진단 부분 | 파일, 파서, 문법 검사, 위치, 오류 출력 |
| compiler의 의미 분석 부분 | 모듈·이름·타입·상속·제네릭과 호출 효과 |
| compiler의 분석·변환 부분 | 제어 흐름, 공유·탈출·수명, 예외·중단·상태 기계, 최적화 |
| compiler의 rustc 연결 부분 | rustc 내부 타입, AST 노드, 툴체인·sysroot, 진단 연결 |
| runtime | 컨테이너·문자열·오류·클래스 보조 기능·동시성 |
| sdk | Rust 함수·타입의 메타데이터와 연결 규약 |
| tests·examples·benchmarks | 실제 입력에서 실행·거부·통합·성능을 검증 |

초기에는 compiler와 runtime 정도의 작은 구조에서 시작한다. 독립 빌드와 의존성 분리가 필요한 시점에 sdk 등의 crate를 분리한다.

## 5. 먼저 정할 언어 계약

아래 정책은 구현 제안이며 W00에서 실행·오류 예제를 붙여 고정한다. 원 대화에서 검토 상태였던 항목은 조사 결과까지 기록한다.

| 영역 | 기본안과 결정할 내용 |
|---|---|
| 문법·선언 | 기준 Python 문법 버전을 정하고 함수 인자·반환·지역·전역·클래스 필드·컨테이너의 타입 선언을 검사한다. 반복 변수는 사전 선언을 허용한다. self 등 문맥에서 타입이 정해지는 바인딩과 람다 인자의 선언 규칙도 명시한다. |
| 정수 | signed i64의 범위, 리터럴 파싱, 최솟값, 산술·시프트·거듭제곱의 넘침을 정의한다. 기본안은 상수의 범위 초과를 컴파일 오류로, 실행 중 넘침을 언어 예외로 처리한다. |
| 수치 연산 | int·float 변환, /·//·%의 결과와 부호, 0 나눗셈, bool의 수치 연산·비교, NaN·무한대와 해시 규칙을 정한다. 디버그와 최적화 빌드의 의미를 일치시킨다. |
| 평가 순서 | 인자와 표현식 평가, 단락 평가, 연쇄 비교, 대입·증분 대입, 기본 인자 생성 시점, 조건의 참·거짓 판정을 명시한다. |
| 타입 | None, optional, 유한 union, isinstance 기반 좁히기, 함수 타입, 제네릭과 제약, 컨테이너의 대입 가능성을 정의한다. mutable list의 원소 타입이 별칭을 통해 깨지는 대입을 검사한다. |
| 문자열 | Unicode 저장·길이·인덱싱·슬라이싱·비교·결합·형식화 규칙을 정한다. Rust String의 바이트 길이를 그대로 언어의 문자열 길이에 사용하지 않는다. |
| 컨테이너 | 음수 인덱스, 범위 오류, 슬라이스 복사와 원본 관계, 딕셔너리 삽입 순서, 키의 동등성·해시, 순회 중 변경을 정의한다. |
| 동일성 | mutable 객체와 클래스 인스턴스의 is 관찰을 보존한다. 숫자·문자열의 is와 id는 저장·인터닝 최적화와 함께 지원 의미를 명시한다. |
| 클래스 | 고정 필드, 생성자, 메서드, 상속, 메서드 검색 순서·super, 클래스 변수, 속성 접근, 지원할 연산 메서드와 property를 정한다. 단일 상속 뒤 다중 상속·MRO까지 조사하고 실제 지원 규칙을 확정한다. |
| 함수·호출 | 위치·키워드·기본 인자, 가변 인자, 함수 포인터·Callable, 람다·클로저, 캡처의 변경·공유를 정의한다. |
| 예외·정리 | 오류 객체·포착·재발생·finally·with와 반환·break·continue의 우선순위를 정의한다. 제너레이터 close와 async 취소에서도 같은 정리 규칙을 쓴다. |
| 모듈 | 정적 import, 상대 import, 심벌 공개, 모듈 초기화와 순환 import의 처리, 타입 전용 import를 정한다. |
| 제한적 리플렉션 | 컴파일 시 생성할 타입·필드·메서드 메타데이터와 허용할 조회를 정한다. 조회 결과도 타입 계약을 만족하게 한다. |
| 스레드 | 작업 생성·합류·채널·동기화 API와 전역 초기화, 스레드 전용 객체, 전달 가능한 객체, 공유 접근을 정의한다. |
| 순환 참조 | 객체 그래프 예제로 정적 처리·약한 참조·별도 회수 방식의 가능성을 검증한다. 암묵적인 누수를 지원 완료로 계산하지 않는다. 지원 방식 또는 명시적인 제한과 진단을 결정한다. |
| 동적 모듈 로딩 | 타입 메타데이터·ABI·수명·기존 호출 최적화에 미치는 영향을 조사한다. 정적 import와 SDK 모듈 등록부터 구현하고 동적 로딩의 지원 계약을 결정한다. |
| 기존 패키지 | 타입 인터페이스만으로 부족한 동적 객체·CPython C API 의존성을 조사한다. 지원 패키지와 API 목록, 포팅·어댑터 방법, 실행 의존성을 명시한다. |

순환 참조·동적 로딩·외부 패키지의 조사에서 기존 요구를 축소하거나 CPython 비의존 목표를 변경해야 하는 선택이 나오면 근거와 구체적인 대안을 정리해 사용자 결정을 받는다. 구현 완료 시점에 검토 상태로 남겨 두지 않는다.

## 6. 메모리·예외·중단을 함께 다루는 설계

### 객체 표현과 분석

숫자·불리언은 가능한 한 값으로 다룬다. list[int]의 원소는 연속된 i64 저장공간을 후보로 삼되 리스트 객체 자체의 동일성과 공유를 보존한다. 분석은 함수 안의 별칭에서 시작해 인자·반환·필드·클로저·전역·스레드·외부 라이브러리를 거치는 관계로 넓힌다.

| 분석 결과 | 표현 후보와 조건 |
|---|---|
| 단독 소유·외부로 나가지 않는 값 | 값·Vec·Box와 정적 해제 |
| 충돌 없는 읽기·변경 구간 | 정적 borrow와 수명 |
| 단일 스레드의 공유 변경 | 참조 카운팅된 객체 핸들과 짧은 내부 대여 |
| 스레드 간 소유권 전달 | 원래 스레드의 별칭 사용까지 고려한 전달 가능한 표현 |
| 여러 스레드의 공유 변경 | 동기화된 객체 핸들·Arc·잠금과 호출 규약 |
| 순환 객체 그래프 | W00·W05에서 결정한 회수·제약 정책 |

동일 객체를 두 인자로 전달하거나 리스트를 순회하며 변경하는 프로그램도 검증한다. Rc<RefCell<T>>를 사용한다면 내부 borrow가 사용자 호출·콜백·yield·await를 가로지르지 않게 변환한다. 잠금 역시 사용자 콜백이나 중단 경계를 가로지르는지 분석한다. 의미상 허용된 입력에서 내부 대여 충돌이나 교착이 생기면 구현 결함으로 다룬다. RefCell의 borrow 검사는 런타임에 수행되고 충돌 시 panic이 발생할 수 있다. [RefCell 문서](https://doc.rust-lang.org/std/cell/struct.RefCell.html)

스레드 경계를 넘는 표현은 객체와 도달 가능한 내부 값 모두를 기준으로 선택한다. 표현을 최적화해 바꾸는 경우에도 기존 핸들·별칭·객체 동일성을 유지한다.

### 예외와 자원 정리

실패 가능한 호출은 결과값과 오류 경로를 자체 표현에 기록하고, 기본 구현에서는 Result 계열의 명시적인 전파를 후보로 삼는다. 언어의 finally·with는 명시적 제어 흐름으로 생성한다. 정상 반환, 예외, break·continue, close, 취소에서 사용자 정리를 실행하고 이어서 저장공간을 회수한다.

finally에서 발생한 반환·예외가 기존 결과를 대체하는 규칙, 사용자 정리에서 추가 오류가 생긴 경우의 규칙도 테스트한다. 초기 산술·인덱스 오류는 이후 try·except에서 포착할 동일한 오류 객체를 사용한다. 첫 작은 예제에서는 미포착 오류를 진단하고 실패 종료한다.

### rustc 연결과 실패 대응

AST 연결 실험은 정수 반환과 타입 오류에서 시작해 외부 runtime 함수, 구조체 필드, 제네릭, 대여·이동, 정상·오류 경로의 자원 회수까지 확장한다. 생성 노드의 Span·식별자·원본 파일 연결과 코드 생성 경로를 고정한 툴체인에서 확인한다.

연결이 막히면 최소 재현으로 콜백 시점·이름 해결·메타데이터 중 부족한 부분을 특정하고 해당 부분만 수정한 rustc 포크와 비용을 비교한다. HIR·MIR 연결을 선택할 경우 정의·타입·쿼리와 MIR 단계의 불변 조건을 공급하는 작업을 포함한다. MIR 최적화에는 상위 쿼리와 대여 검사·drop 변환의 의존 관계가 있다. [MIR 단계와 쿼리](https://rustc-dev-guide.rust-lang.org/mir/passes.html)

## 7. 전체 실행 작업과 완료 기준

체크 표시는 LANGUAGE_SPEC.md에 명시한 현재 지원 범위의 구현·실행 근거가 있는 항목이다. 범용 객체의 소유권 최적화, 미구현 동적 ABI, 별도 Windows 검증을 완료로 확대하지 않는다. 제안과 다른 제한은 사용자 승인 완료를 뜻하지 않으며 11절에 남긴다.

각 작업은 관련 실행 예제·거부 예제·검증 결과와 함께 완료한다. 아래 순서는 하나의 연속 개발 작업 순서이며 기능의 최종 제외 목록이 아니다.

### W00. 언어 계약과 미결정 조사

- [ ] 2절의 사용자 방향과 제안 상태를 유지한 채 5절의 규칙을 구체화한다.
- [x] 수치·평가 순서·공유·예외·클래스·스레드의 성공·실패 예제를 작성한다.
- [x] 파서 후보가 기준 문법과 제네릭·async 구문 및 위치 정보를 처리하는지 검사한다.
- [x] 순환 참조·동적 모듈·기존 패키지 호환의 조사 항목과 판단 근거를 기록한다.
- [x] 클래스 상속·수치 동일성·외부 패키지의 최종 범위처럼 전체 완료에 영향을 주는 결정을 추적한다.

완료 증거는 지원할 동작과 의도된 제한을 입력·결과·오류로 확인할 수 있는 계약이다. rustc 실험 결과에 영향을 받는 선택은 W01·W02와 함께 갱신한다.

### W01. 재현 가능한 빌드 환경

- [x] 설치된 Rust·Python·MSVC·Windows SDK를 실제 경로에서 확인한다.
- [x] 동작하는 nightly 날짜·commit·target과 필요한 컴포넌트를 고정한다.
- [x] compiler의 sysroot·LLVM·링커·동적 라이브러리 탐색을 연결한다.
- [x] Cargo 의존성과 빌드 절차를 고정하고 새 셸에서 재현한다.

완료 증거는 최소 외부 rustc 드라이버의 성공 빌드와 Windows 실행 파일의 실행이다. Python은 비교 검증용으로 사용하며 생성 프로그램의 의존성도 별도로 확인한다.

### W02. rustc 내부 연결

- [x] 메모리에서 정수 함수·호출·분기 AST를 구성해 실행한다.
- [x] 사용자 정의 runtime crate의 함수와 제네릭 함수를 호출한다.
- [x] 구조체 생성·필드 변경·참조·이동·해제를 통과시킨다.
- [x] 의도적인 타입 오류와 대여 위반이 rustc에서 검출되는지 확인한다.
- [x] 미포착 오류·정상 반환 모두에서 자원 회수 경로를 확인한다.
- [x] Python 위치를 유지하는 진단 전달 방법을 정한다.

완료 증거는 여러 입력에 따라 결과가 바뀌는 바이너리와 의미 분석·대여 검사·runtime 연결이 실제로 수행된 기록이다. 중간 .rs 파일 생성 단계를 생략한 빌드 경로를 확인한다.

### W03. Python 입력부터 실행까지의 기본 경로

- [x] check·build·run의 CLI와 파일·파싱 오류를 구현한다.
- [x] 타입 선언·이름 해결·함수 시그니처·호출 검사를 구현한다.
- [x] int·bool·None, 변수·대입·산술·비교·단락 평가를 구현한다.
- [x] if·while·for·range·break·continue·return·재귀를 구현한다.
- [x] 출력과 기본 오류 객체, 부동소수점 연산을 연결한다.
- [x] 자체 표현에서 Rust AST 생성까지 모든 정상 입력을 연결한다.

완료 증거는 두 수의 최댓값, 합계 반복, 재귀 함수가 .py에서 실행 파일로 빌드되는 것이다. 상수·실행 중 넘침과 음수 //·%도 확인한다. 이 시점부터 실제 기능이 있는 중간 빌드로 기록한다.

### W04. 모듈·함수 호출·제네릭

- [x] 여러 .py 파일과 패키지의 정적 import·상대 import를 해결한다.
- [x] 모듈 초기화·전역 타입·초기화 전 접근을 처리한다.
- [x] 키워드·기본·가변 인자와 함수 타입·명명 함수 객체를 구현한다.
- [x] 제네릭 함수·타입 매개변수·제약·구체화와 재귀 인스턴스를 처리한다.
- [x] 외부 함수의 타입·공유·오류 효과를 표현할 메타데이터를 정의한다.

완료 증거는 여러 모듈의 제네릭 함수를 서로 다른 타입으로 호출하는 프로그램이다. import 오류·중복 정의·타입 제약 위반·초기화 오류를 원본 위치로 진단한다.

### W05. 기본 자료구조와 공유 객체

- [x] str·list·tuple·dict·set·optional·union을 구현한다.
- [x] 인덱스·슬라이스·순회·comprehension과 주요 연산을 연결한다.
- [x] Unicode, 음수 인덱스, 딕셔너리 순서·해시, union 좁히기를 구현한다.
- [x] 생성·변경·인자·반환에서 공유 핸들과 객체 동일성을 보존한다.
- [x] W00의 순환 참조 정책을 실제 생성·회수·거부 사례로 구현한다.

완료 증거는 b = a 이후 b의 수정이 a에 보이는 프로그램, 같은 객체를 두 인자로 전달하는 프로그램, 순회 중 변경과 슬라이스 결과가 계약대로 동작하는 프로그램이다.

### W06. 자동 소유권·수명과 클로저

- [ ] 함수 안의 별칭·탈출·살아 있는 값과 해제 지점을 분석한다.
- [ ] 함수 간 인자·반환·필드·컨테이너 접근 효과를 전파한다.
- [ ] 단독 소유·대여·공유 표현을 선택하고 불필요한 복사를 줄인다.
- [x] 람다·클로저의 읽기·변경 캡처와 함수 밖으로의 탈출을 구현한다.
- [ ] 별칭에 영향을 주는 호출에서 분석 결과를 올바르게 갱신한다.

완료 증거는 반환한 클로저가 다른 함수와 같은 객체를 수정하는 프로그램이다. 단독 소유 사례에서는 분석 결과와 생성 코드로 불필요한 공유 비용이 제거됐음을 확인한다. 안전한 표현을 만들 수 없는 입력은 이유와 위치를 진단한다.

### W07. 클래스·상속·다형성·리플렉션

- [x] 고정 필드·생성자·메서드·클래스 변수와 제네릭 클래스를 구현한다.
- [x] 기반 타입의 참조, 오버라이드, 동적 디스패치, super를 구현한다.
- [x] W00에서 확정한 상속·MRO 규칙과 필드 저장 방식을 연결한다.
- [x] 계약에 포함한 연산·순회·속성 메서드를 연결한다.
- [x] 타입·선언 필드·메서드의 제한적 조회용 메타데이터를 생성한다.

완료 증거는 기반 타입으로 보관한 하위 객체에서 실제 하위 메서드를 호출하는 프로그램과 상속·필드 공유를 결합한 프로그램이다. 구조 변경이 제한된 동작은 명세의 진단과 일치해야 한다.

### W08. 예외·컨텍스트 관리와 모든 정리 경로

- [x] raise·try·except·else·finally·재발생과 오류 타입 선택을 구현한다.
- [x] 산술·인덱스·입출력·SDK 오류를 같은 언어 오류 전파에 연결한다.
- [x] 반환·break·continue·중첩 finally의 제어 이전을 구현한다.
- [x] with와 사용자 진입·종료 메서드를 구현한다.
- [x] 원본 호출 위치를 포함한 오류 추적과 자원 회수를 검증한다.

완료 증거는 정상·오류·재발생·조기 반환 각각에서 정리가 규칙에 맞게 한 번씩 실행되는 프로그램이다. 변경 가능한 객체를 공유한 상태에서 오류가 나도 기존 부작용과 객체 상태가 보존돼야 한다.

### W09. 제너레이터와 실행 중단

- [x] yield·재개 상태·캡처된 값·종료 상태를 구현한다.
- [x] next·send·throw·close·yield from과 StopIteration 전달을 연결한다.
- [x] 중단 중 객체 공유와 수명을 보존한다.
- [x] 반복 종료·명시적 close·예외에서 finally·with를 연결한다.
- [x] 중단 경계의 내부 대여를 제거하고 필요한 객체를 상태에 보관한다.

완료 증거는 값을 주고받는 제너레이터, 예외를 주입하는 제너레이터, 중간 close 시 정리되는 제너레이터다.

### W10. 비동기와 취소

- [x] async 함수·await·태스크·상태 기계와 최소 실행기를 구현한다.
- [x] 비동기 대기·타이머와 종료·예외·취소 규칙을 연결한다.
- [x] async for·async with와 해당 프로토콜을 구현한다.
- [x] await 전후의 객체 수명·공유·재진입과 정리를 검증한다.
- [x] 작업이 취소되거나 사용이 끝난 상태의 자원을 회수한다.

완료 증거는 여러 작업이 대기를 겹쳐 수행하고 결과를 모으는 프로그램이다. 중간 취소·오류에서도 정리 순서와 공유 데이터가 계약과 일치해야 한다. 실행기는 검증 가능한 기존 Rust 라이브러리와 자체 최소 구현을 비교한 뒤 선택한다.

### W11. 전역 상태와 멀티스레드

- [x] 전역 초기화·단일 초기화·변경 가능한 전역을 구현한다.
- [x] 스레드 생성·합류·결과·예외·채널·공유 동기화를 제공한다.
- [x] 스레드·클로저·큐·라이브러리 경계를 넘는 객체 그래프를 분석한다.
- [x] 전달·공유에 맞는 표현과 잠금·스레드 접근 규칙을 적용한다.
- [x] 종료·실패·재진입·동일 객체 중복 인자의 잠금 동작을 검증한다.

완료 증거는 여러 스레드의 공유 변경, 전역 초기화 경쟁, 작업 오류 후 합류가 완료되는 프로그램이다. 스레드 전용 값의 잘못된 전달은 컴파일 오류 또는 명시한 경계 검사로 처리한다.

W11까지와 관련 의미 검증이 통과하면 라이브러리 개발을 시작하는 기본 언어 완료 지점으로 삼는다.

### W12. 프로그램 전체 분석과 성능

- [ ] 호출 그래프 전체의 별칭·탈출·수명·스레드 효과를 보수적으로 전파한다.
- [x] 정적 호출·제네릭 구체화·불필요한 할당·참조 관리 제거를 검증한다.
- [x] 값·연속 저장공간·대여 표현의 선택을 개선한다.
- [x] MIR·LLVM 출력으로 핵심 계산의 실제 연산과 호출을 확인한다.
- [x] 정수 반복·함수 호출·컨테이너·문자열·공유·병렬 작업을 측정한다.
- [x] 최적화 전후의 결과·오류·평가 순서·부작용을 비교한다.

완료 증거는 수작업 Rust와 CPython을 포함한 재현 가능한 비교다. 툴체인·타깃·설정·입력·반복 횟수와 실행 시간·메모리·컴파일 시간을 기록한다. 외부 입력과 결과 확인으로 계산 제거를 방지한다. 성능 목표의 수치는 첫 기준 측정 후 작업별로 정하고 실제 판정 전까지 공개한다.

정적으로 값 연산으로 표현되는 계산에서 Rust에 가까운 코드를 얻고, 공유·문자열·동기화가 필요한 작업에서는 필요한 런타임 비용과 추가 비용을 설명할 수 있어야 한다. 관측 결과에 따라 비용이 큰 경로를 수정한다.

### W13. Python 라이브러리 호환과 Rust 확장 SDK

- [x] 재컴파일할 순수 Python 모듈의 타입 인터페이스와 import·빌드 경로를 구현한다.
- [x] 타입이 없는 기존 소스에 필요한 주석·분석·경계 검증의 적용 규칙을 정한다.
- [x] CPython 객체·C API에 의존하는 확장 패키지의 요구 기능과 지원 경로를 조사한다.
- [x] 지원 대상으로 정한 패키지·버전·API와 실행 의존성을 명시하고 실제 예제로 검증한다.
- [x] Rust 함수·클래스·버퍼를 Python import 형태로 호출하는 SDK를 구현한다.
- [x] 타입·표현·생성·공유·보관·해제·오류·스레드 계약을 메타데이터로 제공한다.
- [x] 동일 툴체인에서 crate를 함께 빌드하는 경로를 구현한다.
- [ ] 동적 로딩을 채택하면 버전·C ABI·핸들·해제·로드 수명을 구현하고 검증한다.
- [x] 네이티브 타입·제네릭의 정적 연산 확장은 타입 검사와 lowering까지 연결한다.

완료 증거에는 최소한 다중 모듈의 순수 Python 패키지, Rust 수치 함수, Rust 소유 버퍼 객체, 오류·콜백·스레드 규칙이 있는 Rust 패키지를 포함한다. 선택한 기존 외부 패키지도 실제 입력부터 결과까지 검사한다. 이름만 같은 빈 어댑터는 해당 API의 완료 증거가 될 수 없다.

지원 대상으로 정한 외부 패키지를 연결한 프로그램도 W14의 CPython 비의존 실행 검증에 포함한다. 이 조건과 충돌하는 호환 경로는 필요한 목표 변경과 대안을 사용자에게 제시하고, 결정과 검증이 끝날 때까지 해당 작업을 미완료로 기록한다.

기존 CPython 확장 패키지는 Python 객체 구조와 호출 규약에 대한 의존성을 가진다. 지원 범위 결정 시 이를 명시한다. PyO3의 Python 모듈·임베딩 경로는 참고 사례로 조사했고, 별도 바이너리 SDK는 호출 ABI와 데이터 레이아웃을 함께 정의한다. [Python 객체 구조](https://docs.python.org/3/c-api/structures.html) · [PyO3 가이드](https://pyo3.rs/main/) · [Rust ABI](https://doc.rust-lang.org/reference/items/external-blocks.html#abi) · [Rust 타입 레이아웃](https://doc.rust-lang.org/reference/type-layout.html)

### W14. 통합·배포와 전체 완료

- [x] 아래 8절의 기능 간 결합 프로그램을 실행한다.
- [x] debug·최적화 빌드에서 결과·오류·부작용이 같은지 비교한다.
- [x] clean build와 기록된 설정의 재빌드를 확인한다.
- [x] compiler의 툴체인·DLL 의존성과 생성 프로그램의 실행 의존성을 분리해 검사한다.
- [ ] CPython·Rust 개발 환경이 없는 Windows 환경에서 생성 프로그램을 실행한다.
- [x] 지원 기능·제한·열린 결정의 최종 결과와 사용·빌드 방법을 정리한다.
- [ ] 전체 기능 표와 검증 결과를 대조하고 남은 필수 작업을 마친다.

검증 환경에 접근할 수 없는 항목은 미검증으로 남기고 전체 완료 판정을 보류한다. 지원 범위가 바뀌면 원래 요구와 변경 근거를 기록한다.

## 8. 최종 통합 검증 프로그램

| 사례 | 함께 검증할 기능 | 완료 증거 |
|---|---|---|
| 다중 모듈 계산 프로그램 | import, 타입, 제네릭, 함수, 자료구조, 예외 | 모듈 초기화와 계산·오류 결과가 기대값과 일치 |
| 공유 객체 프로그램 | list·dict, 동일성, 함수·클래스·클로저의 별칭, 예외 | 모든 관찰 지점에서 변경·정리 결과가 일치 |
| 객체 다형성 프로그램 | 상속, 메서드 선택, super, 제네릭, 리플렉션 | 실제 객체 타입에 맞는 동작과 선언 메타데이터 확인 |
| 스트리밍 프로그램 | 제너레이터, send·throw·close, with·finally | 정상·중단·오류 종료의 정리 순서와 결과 확인 |
| 비동기 프로그램 | await, 공유 객체, 취소, async with | 대기 중 객체 보존과 취소·오류 전파 확인 |
| 병렬 프로그램 | 클로저·전역·스레드·채널·동기화·예외 | 경쟁·실패 이후에도 합류·정리가 끝나고 데이터 일치 |
| Rust 확장 프로그램 | 네이티브 함수·버퍼·보관·콜백·오류·스레드 | 복사·공유·수명과 오류가 계약대로 전달됨 |
| 전체 기능 결합 프로그램 | 모듈의 제네릭 클래스가 데이터를 공유하고 generator·async·thread·SDK를 통해 처리 | 정상·실패·취소 입력에서 결과와 회수 상태를 검증 |
| 배포 프로그램 | 전체 기능과 빌드·실행 환경 분리 | 개발 환경이 없는 PC에서 같은 입력과 결과로 실행 |

기능별 회귀 검사는 해당 작업과 함께 추가한다. 지원 의미가 Python과 같은 범위는 CPython과 차등 비교하고, 고정 폭 정수 등 다른 규칙은 이 언어의 계약으로 검사한다. 내부 구현을 그대로 반복하는 테스트보다 입력에서 관찰 가능한 결과·오류·부작용·정리에 집중한다.

## 9. 의존 관계와 연속 진행 방식

```mermaid
flowchart LR
    W00["W00 언어 계약"] --> W03
    W01["W01 환경"] --> W02["W02 rustc 연결"]
    W02 --> W03["W03 기본 경로"]
    W03 --> W04["W04 모듈·제네릭"]
    W04 --> W05["W05 자료구조"]
    W05 --> W06["W06 소유권·클로저"]
    W06 --> W07["W07 객체 모델"]
    W07 --> W08["W08 예외·정리"]
    W08 --> W09["W09 제너레이터"]
    W09 --> W10["W10 비동기"]
    W10 --> W11["W11 스레드·전역"]
    W11 --> W12["W12 최적화"]
    W11 --> W13["W13 라이브러리"]
    W12 --> W14["W14 통합·배포"]
    W13 --> W14
```

W00·W01·W02의 조사와 작은 실험은 함께 진행할 수 있다. 구현 중 독립된 자료형·runtime·테스트 작업도 병렬화할 수 있으나 메모리 표현과 오류 전파의 공통 계약은 먼저 맞춘다. 전체 구현 시간의 추정은 W02와 W06에서 실제 난도와 생산 속도를 관측한 뒤 갱신한다.

개발을 시작하면 작업별 구현, 의미 검증, 통합 검증, 문서 상태 갱신을 이어서 수행한다. 복구 가능한 빌드·타입·런타임 오류는 원인을 찾아 고치고 다음 작업으로 진행한다. 중간 시연이 끝나도 남은 필수 작업을 계속 수행한다. 실제 권한·환경·설계 결정으로 진행이 막히면 막힌 작업과 독립적인 나머지 작업을 우선 진행하고 필요한 결정을 구체화한다.

대화나 실행이 끊길 때에는 이 문서에 마지막으로 검증한 작업, 바뀐 설계, 정확한 검증 명령·결과, 남은 실패, 다음 작업을 남긴다. 이어지는 개발은 그 상태에서 재개한다.

### 개발 착수용 지시문

> 이 ROADMAP.md의 W00부터 W14까지를 하나의 개발 과제로 수행한다. 사용자 방향을 유지하면서 필요한 설계 결정을 검증하고, Python 입력부터 네이티브 실행까지 실제 경로에 모든 최종 기능을 연결한다. 각 작업의 실행·거부·통합 검증을 통과한 후 다음 작업을 이어간다. 기본 예제와 v0.1은 중간 점검으로 기록하며, 전체 기능·최적화·라이브러리·배포의 완료 기준을 충족할 때 최종 결과를 보고한다. 아직 검증하지 못한 항목과 요구 변경이 필요한 결정은 근거와 함께 명시한다.

## 10. 전체 완료 판정표

- [x] 타입을 명시한 Python 프로젝트에서 실제 네이티브 프로그램을 빌드할 수 있다.
- [x] 중간 .rs 파일 생성 단계 생략과 rustc 분석·최적화 경로가 확인됐다.
- [x] 기본 타입·컨테이너·모듈·함수·제네릭의 의미와 오류가 검증됐다.
- [x] 객체 공유·소유권·수명·클로저가 결합된 프로그램이 동작한다.
- [x] 클래스·상속·다형성·제한적 리플렉션이 명세대로 동작한다.
- [x] 예외·finally·with·제너레이터·async 취소의 정리가 동작한다.
- [x] 전역·멀티스레드·객체 전달·동기화·실패 종료가 검증됐다.
- [ ] 순환 참조와 동적 로딩의 최종 지원 정책에 구현·검증이 대응한다.
- [x] 기존 라이브러리의 명시한 호환 범위와 Rust SDK의 실제 패키지가 검증됐다.
- [x] 결과 검증을 포함한 시간·메모리·컴파일 시간의 비교가 재현된다.
- [x] 기능 간 결합 프로그램이 debug·최적화 빌드에서 통과한다.
- [ ] 생성 프로그램이 CPython·Rust 개발 도구가 없는 목표 환경에서 실행된다.
- [ ] 전체 W00~W14의 필수 작업과 최종 결정이 완료됐으며 검증 기록이 있다.

## 11. 구현 진행 기록

직접 Rust AST → rustc → 네이티브 실행, 언어 기능과 SDK를 통합했다. 최적화 전 통합 지점의 **전체 433개 테스트가 독립된 새 target의 clean build에서 모두 통과**했다. `cargo fmt --all --check`와 새 셸의 `setup.ps1`도 통과했다. 당시 로그는 `target/workspace-verification.log`, 재빌드 결과는 `target/clean-build-result.json`, 원본 증거는 `target/repro/0f72cb0d0cf24226b0d27af342318c39`에 있다. 공유 리스트 쓰기와 진입 모듈 scalar 저장을 개선한 최신 검증 및 같은 10종의 속도·peak 메모리 전후 비교는 benchmarks/SHARED_OPTIMIZATION.md (`benchmarks/SHARED_OPTIMIZATION.md`)에 기록한다. 이전 추가 특화의 475개 검사 기록은 benchmarks/SPECIALIZATION.md (`benchmarks/SPECIALIZATION.md`), 1차 병목 최적화 기록은 benchmarks/OPTIMIZATION.md (`benchmarks/OPTIMIZATION.md`)에 보존한다. 아래 미구현 범위와 별도 Windows 검증 때문에 전체 W00~W14 완료 판정은 보류한다.

- W01: 고정 GNU 호스트, rustc-dev/LLVM, 번들 rust-lld와 사용자 PATH를 바꾸지 않는 스크립트로 빌드한다. 새 PowerShell 셸에서 설치·빌드를 재현했다. MSVC 통합 프로그램의 실제 빌드·실행과 OS DLL import를 확인했다.
- W02~W03: 메모리에서 구성한 AST를 실제 rustc에 전달한다. 의도적인 타입 오류 E0308과 대여 오류 E0506을 검사했다. 원본 위치, checked i64·f64, 재귀·분기·반복, check/build/run/inspect가 동작하며 중간 .rs 파일을 생성하지 않는다.
- W04: 정적 다중 모듈, 조건문·함수 내부 import, 초기화 실패 후 재시도, 순환과 부분 초기화, 별칭의 값 복사·공유 의미를 연결했다. 실패한 세대의 export와 의존 클래스를 ImportError로 무효화한다. modules 34개, 동적 인자 전개 9개, 제네릭 5개가 통과했다. 제네릭 함수 기본값은 한 번 평가하고 제네릭 클래스 본문·저장공간은 사용한 구체 타입마다 만든다.
- W05: str/list/tuple/dict/set, live dict view, comprehension, finite union, 동적 tuple 슬라이스·동등성·순서 비교를 구현했다. NaN 별칭의 키·컨테이너 의미와 Unicode scalar를 보존한다. 고정 tuple·함수·Callable은 슬롯 12개, tuple[T, ...]는 가변 길이다. 강순환 생성은 쓰기 전에 ValueError로 거부하며 이전 값을 유지한다. 동시 역방향 간선·캡처·중단 상태도 검사한다.
- W06: 반환 closure·nonlocal·자기/상호 재귀, 실제 캡처 Cell과 weak 내부 context를 구현했다. scalar list 인자의 읽기·쓰기·반환·보관·캡처·탈출 효과를 재귀 호출의 고정점까지 전파하고 비탈출 helper에 ListBorrow ABI를 선택한다. 지역 OwnedList·문자열 대여·관찰자 없는 진입 모듈 scalar의 지역 저장을 연결했다. 중복 인자·변경 중 순회·재귀·기본 인자·불명 호출의 공유 fallback을 ownership 10개로 검증했다. 보수적으로 비공유를 증명한 scalar local dict/set에도 전용 저장 표현을 선택한다. 추가 특화에서는 int 키에 전용 해시·IndexMap/IndexSet을 선택하고, 비음수임을 증명한 인덱스는 안전한 직접 접근 경로를 사용한다. 닫힌 fresh scalar list가 확인된 worker에게만 전달되고 모두 join했으며 callback 없는 순회일 때는 잠금을 한 번 잡는다. 이번에는 SourceMap의 원본·생성 심벌 대응으로 실제 로더 경로의 진입 scalar를 선택한다. 사용자 밑줄 이름·정의 전 읽기·함수/클래스/클로저의 관측·import metadata의 숨은 전역 조회와 불확실한 초기화·정리 경로는 기존 Global 저장을 유지한다. 별칭·반환·캡처·중단·불명 호출처럼 보관 가능성이 있는 경로에는 기존 fallback을 유지한다. 모든 객체·동시성에 대한 최적화 완료는 아니며 최신 전후 결과는 공유 리스트 최적화 기록 (`benchmarks/SHARED_OPTIMIZATION.md`), 이전 기록은 SPECIALIZATION.md (`benchmarks/SPECIALIZATION.md`)와 OPTIMIZATION.md (`benchmarks/OPTIMIZATION.md`)에 분리한다.
- W07: C3·가상 호출·직접 super 접근, class default·instance shadow, 메서드 동일성·동등성, property/setter·staticmethod/classmethod, 제한적 type/getattr/hasattr/setattr를 연결했다. classes 14개와 native classes 19개가 통과했다. 반복문 안 class 정의는 세대별 저장공간 혼합을 허용하지 않고 원본 위치에서 진단한다.
- W08: 공유 예외 core, typed args/value/사용자 필드·메서드·속성, lazy str/repr, cause/context/traceback 변경, 특별 메타데이터와 OSError 계층을 연결했다. 자동 AttributeError는 실제 수신자와 이름을 보존한다. 예외 재발생·체인 복구, 실제 하위 예외의 C3 super, tuple 결합·반복과 args 증분 대입을 검증했다. exception_args 22개, exceptions 20개, exception_reflection 3개, 원본 모듈·제네릭·중단 프레임 traceback 5개가 통과했다.
- W09~W10: generator send/throw/close/yield from·typed StopIteration.value, generator method, async for·gather·취소 후 await 정리가 동작한다. generator 16개와 async 13개가 통과했다. 숨은 인자·수신자·callee·팩·누적 컨테이너·iterator·보류 반환/오류·with manager의 중단 중 참조와 종료 후 해제를 graphs 11개·temporary_graphs 12개로 검증했다. 동기 임시 자기 Task 인자는 허용하고 중단·완료 결과에서의 강순환은 거부한다. Task 결과의 거부된 payload를 잠금·대여 밖에서 해제하는 재진입 회귀 2개도 통과했다.
- W11: 실제 worker·typed Queue·join·공유 전역·함수값·클래스와 native callback을 연결했다. 동적 payload와 후속 쓰기의 전달 검사를 보존하며 스레드 테스트 26개가 통과했다. 항상 전달 가능한 정적 타입은 반복 검사를 생략한다. 함수 정의 여부는 atomic cache로 검사하면서 정의 전 평가 순서와 초기화 재시도를 보존한다.
- W12: Rust/CPython과 같은 입력·알고리즘·검증 결과의 6종을 각 7회 재측정했다. 최초 snapshot은 `benchmarks/baseline-results.json`, 최종은 `benchmarks/latest-results.json`, 시간·peak 메모리·빌드 시간·해석은 `benchmarks/README.md`에 보존한다. 모든 작업이 같은 최종 compiler SHA256과 source fingerprint를 사용했으며 빌드 중 소스 변경은 없었다. pyrustc/Rust/CPython의 중앙 실행 시간(ms)은 loop 8.402/7.669/110.215, list 18.724/14.966/180.891, function 13.526/8.421/155.955, string 28.407/18.352/48.613, shared 27.542/12.606/56.769, parallel 16.121/15.446/486.046이다. 프로세스 시작 비용을 포함하며 이 6종 밖으로 속도 배율을 일반화하지 않는다. 정의 flag·문자열·공유 쓰기·상수 나머지·진입 모듈 저장을 개선했으며, MIR의 i64 함수·분기와 LLVM의 입력 루프·srem·검사된 덧셈도 `target/inspection`에서 확인했다.
- W12 추가 특화: 원래 10종 알고리즘·입력을 유지한 채 당시 기준선의 실행 파일을 보존하고 CPython·PyPy·RustPython·Rust와 같은 실행에서 비교했다. Cold 메모리는 7개 새 프로세스 peak의 중앙값, warm 메모리는 3개 새 지속 프로세스 lifetime peak의 중앙값이다. 주 속도 7개 표본과 추가 메모리 프로세스의 시간은 합치지 않는다. 이 차수의 475개 검사 및 결과·감사·재현은 SPECIALIZATION.md (`benchmarks/SPECIALIZATION.md`), audit-specialization.py (`scripts/audit-specialization.py`), report-specialization.py (`scripts/report-specialization.py`)에 보존한다. 이전 1차 최적화의 457개 검사·compiler `ED25CF18…` 결과도 별도로 보존한다.
- W12 공유 리스트 최적화: 중간 관측·별칭·전역 접근·콜백·불명 호출이 없고 종료를 증명한 순수 worker들이 fresh `list[int]`에 append한 뒤 모두 join하는 닫힌 구간을 선택한다. worker 단위로 잠금을 유지하며 대여 저장공간에 추가하고, 정상 반환·오류에서도 저장공간을 복원한 뒤 잠금을 해제한다. worker 내부의 추가 순서를 유지하며 조건을 충족하지 않는 worker는 append별 잠금 경로를 사용한다. SourceMap 기반 진입 scalar 지역 저장과 함께 적용하며 원래 10종 알고리즘·입력을 유지한다. CPython JIT 활성 비교를 포함한 최신 속도·peak 메모리 결과와 감사·재현 방법은 SHARED_OPTIMIZATION.md (`benchmarks/SHARED_OPTIMIZATION.md`), audit-shared.py (`scripts/audit-shared.py`), report-shared.py (`scripts/report-shared.py`)에 기록한다.
- W13: schema1 metadata/.pyi 교차 검사, 실제 Cargo artifact와 runtime build identity·target 확인을 구현했다. Rust generic 함수의 int/float 특수화, Buffer 소유·별칭·보관, 오류·callback·thread를 SDK 10개 및 crate 단위 검사로 검증했다. gcd 0.1.0의 명시한 API는 주석만 추가한 원본 알고리즘으로 625개 입력을 차등 검사했다. 정적 SDK와 지정 패키지 범위를 일반 PyPI/C API·동적 ABI 호환으로 확대하지 않는다.
- W14: integration은 모듈·제네릭·property·closure·thread·generator·async 취소·with·SDK·gcd를 결합한다. 정상·native error 입력 모두 debug/최적화 결과와 정리 순서를 비교한 2개 검사가 통과했다. MSVC ZIP `dist/integration-x86_64-pc-windows-msvc.zip`을 생성하고 별도 디렉터리에 풀어 내장 Windows PowerShell 5.1의 `test-package.ps1`로 두 모드를 다시 통과했다. OS 변수·empty PATH 환경이며 import는 KERNEL32·Windows 동기화 API·ntdll·bcryptprimitives뿐이다. compiler의 rustc_driver·libgcc 의존성과 구분해 기록했다. 라이선스·출처·SHA256·실행 검사 스크립트를 패키지에 포함했다.

남은 범위는 보수적으로 선택한 scalar local list/dict/set 외 일반 객체에 대한 프로그램 전체 별칭·탈출·수명 최적화, 그리고 원 대화의 열린 기능과 현재 제한의 최종 범위 판정이다. 강순환 수집·일급 모듈 값·동적 SDK ABI·일반 CPython C 확장 호환은 구현하지 않았다. 중첩 제네릭/제네릭 메서드, 모든 사용자 연산·동기 순회 프로토콜, scalar 객체 동일성 등도 LANGUAGE_SPEC의 명시한 범위 밖이다. 이를 사용자 요구에서 삭제하거나 승인 완료로 처리하지 않는다.

개발 도구가 실제로 없는 별도 Windows 시스템은 현재 접근하지 못했다. 호스트의 환경 변수 격리·PE 검사·PowerShell 5.1 실행으로 해당 검증을 대체해 완료 표시하지 않는다. 전달한 ZIP의 `test-package.ps1`를 그 시스템에서 실행하면 SHA256·출력·OS 기록을 남길 수 있다.

개발 검사는 `.\scripts\cargo.ps1 test --workspace --locked`, 독립 재빌드는 `.\scripts\verify-clean-build.ps1`, 전체 측정은 `.\scripts\benchmark.ps1 -Workload all`, 배포는 `.\scripts\package-example.ps1`다. 상세 사용법은 README.md에 있다.

## 12. HTTP 기본 기능과 FastAPI·Django 지원 확장 계획

2026-12-11에 요청한 추가 목표다. 이 절의 H00~H14는 전체 완료 기준을 정의한다. 구현을 시작했으며 [현재 구현과 검증 범위](../../../docs/guides/compatibility.md)를 별도로 기록한다. 기존 490개 회귀 검사·Windows 네이티브 빌드·벤치마크 기록은 11절의 해당 시점 결과다. 일부 기반 구현의 성공을 원본 프레임워크 전체 완료로 표시하지 않는다.

### 12.1 목표와 지원 판정

사용자가 Python HTTP API와 기존 FastAPI·Django 애플리케이션을 작성하면, 의존성과 애플리케이션을 분석하고 필요한 Rust HTTP 구현을 연결해 네이티브 서버를 만든다. 사용자에게 별도의 Rust 서버를 작성하거나 프레임워크 API를 전용 API로 다시 작성하도록 요구하지 않는다. 운영 이미지에는 CPython·libpython·Rust 개발 도구가 필요하지 않아야 한다.

최종 범위에는 FastAPI의 모델 검증·의존성 주입·OpenAPI·요청 수명·스트리밍·WebSocket과 Django의 앱 초기화·모델·ORM·마이그레이션·트랜잭션·템플릿·인증·세션·관리자가 포함된다. Hello World, URL 일부 연결, 메모리 DB 모형은 중간 점검이다. 프레임워크 전체 지원의 완료 증거로 사용하지 않는다. 지원 버전·DB·API·선택 패키지별 상태와 미구현 항목을 계속 추적한다.

기존의 타입 명시·i64·고정 필드 경로는 유지한다. 프레임워크 호환에는 별도의 동적 값·객체 ABI가 필요하므로, 기존 strict 계약과 framework compatibility 계약을 명시적으로 나눈다. 기존 Any·동적 속성·강순환 제한을 모든 코드에서 일괄 해제하지 않는다. 새 호환 경로에서 필요한 Python 의미를 구현하고 두 경계의 값·동일성·공유·오류를 검사한다. 이 구분은 프레임워크의 동적 기능을 삭제한다는 뜻이 아니다.

### 12.2 조사 기준과 버전 고정

첫 기준 후보는 FastAPI **0.167.0**, Django **6.1.4**, 의미 비교용 CPython **3.14**다. 조사일의 실제 출시 태그를 기준으로 하며, 구현 시작 시 resolver를 실행해 transitive 의존성·소스·wheel·Rust crate·라이선스·툴체인·target의 정확한 버전과 SHA256을 고정한다. Django 5.2 LTS는 추가 검증 행렬로 둔다. 최신 버전 문자열만 모아 호환되는 lock으로 간주하지 않는다.

- FastAPI 후보와 Python 지원 범위는 [공식 릴리스 노트](https://fastapi.tiangolo.com/release-notes/#01670-2026-12-10)와 [0.167.0 metadata](https://raw.githubusercontent.com/fastapi/fastapi/0.167.0/pyproject.toml)에서 확인했다. Starlette·AnyIO·Pydantic·typing 관련 패키지와 계측 의존성까지 추적한다. `standard` extras의 테스트·템플릿·업로드·설정·CLI 의존성도 별도 목록으로 유지한다.
- Django 후보와 Python 지원 범위는 [다운로드 페이지](https://www.djangoproject.com/download/)와 [6.1.4 metadata](https://raw.githubusercontent.com/django/django/6.1.4/pyproject.toml)에서 확인했다. asgiref·sqlparse·OS별 tzdata와 실제 앱이 선택한 DB·캐시·인증 의존성을 함께 고정한다.
- 네트워크 계약은 [ASGI 본체](https://asgi.readthedocs.io/en/stable/specs/main.html), [HTTP/WebSocket](https://asgi.readthedocs.io/en/stable/specs/www.html), [lifespan](https://asgi.readthedocs.io/en/stable/specs/lifespan.html), [WSGI PEP 3333](https://peps.python.org/pep-3333/)를 기준으로 한다.
- 기존 [SDK 계약](../../../examples/sdk/README.md), [타입 표현](../../../crates/compiler/src/types.rs), [native import 선택](../../../crates/compiler/src/modules.rs), [SDK 호출](../../../crates/compiler/src/backend/sdk.rs), [Task 실행기](../../../crates/runtime/src/task.rs)를 확장 지점으로 사용한다. 조사한 기능을 master 브랜치에서 구현할 때에는 반드시 고정한 출시 소스와 다시 대조한다.

H00의 산출물은 `compat/web/manifest.toml`, 의존성 lock·소스 출처, API 지원표, upstream 검사 목록, 재현 명령으로 잡는다. 이 경로와 이후 새 파일명은 생성할 산출물의 계획이며 현재 CLI/API로 제공된다는 의미가 아니다.

### 12.3 목표 구조

```mermaid
flowchart TD
    A["원본 FastAPI·Django 앱 / Python HTTP API"] --> B["버전 lock·의존 모듈·설정·자원 수집"]
    B --> C["이름·타입·호출·동적 기능 분석"]
    C --> D["기존 정적 특수화 + 네이티브 객체 호환 ABI"]
    D --> E["메모리상 Rust AST → rustc → 서버 실행 파일"]
    P["Pydantic·DB·표준 모듈 native adapter"] --> E
    R["Tokio·Hyper·HTTP client·TLS"] --> E
    E --> I["Linux / Windows 실행 이미지"]
    N["실제 HTTP 요청"] --> I
    I --> G["ASGI / WSGI 어댑터"]
    G --> F["컴파일된 실제 framework callable"]
    F --> U["사용자 핸들러·모델·DB·템플릿"]
```

Rust HTTP 엔진은 연결·HTTP framing·입출력을 담당하고, FastAPI·Django의 라우팅·미들웨어·모델 의미는 실제 프레임워크 경로에서 유지한다. 공통 서버는 Hyper/Tokio 기반 ASGI·WSGI를 우선한다. Axum은 별도 기본 HTTP facade에 사용할 수 있지만 기존 framework 동작을 임의의 Axum route로 대체하는 근거로 사용하지 않는다. 클라이언트는 reqwest 등의 Rust 구현을 Python 호환 계층 아래에 둔다. [Hyper](https://docs.rs/hyper/latest/hyper/), [Tokio](https://docs.rs/tokio/latest/tokio/), [Axum](https://docs.rs/axum/latest/axum/), [reqwest](https://docs.rs/reqwest/latest/reqwest/)

HTTP·framework 의존성은 사용한 import와 빌드 프로필에 따라 포함한다. HTTP를 사용하지 않는 기존 프로그램에 동적 객체·네트워크 의존성과 실행 비용을 일괄 추가하지 않는다.

### 12.4 공통 설계 결정

1. **원본 API와 이름 해결.** 실제 import와 canonical binding이 호환 대상임을 확인한 뒤 native API를 선택한다. 사용자 `requests.py`, import 별칭, 지역 변수·같은 이름 인자, 재대입을 기존 규칙대로 처리한다. 지원하지 않는 API·인자·의존성은 원본 위치에서 진단하고 지원표에 남긴다. 이름 문자열만 보고 호출을 치환하지 않는다.
2. **동적 값과 메타데이터.** framework용 `Value`·객체·클래스·모듈·호출 인자 ABI를 추가한다. bytes·buffer·혼합 매핑·동적 속성·Python 정수·문자열 의미와 정적 값의 boxing 경계를 정한다. 일반 함수 decorator, metaclass, descriptor, 동적 class 생성, 함수 signature·annotations·defaults·wrapped chain과 inspect/typing을 실제 실행 순서대로 구현한다. 프레임워크 내부 코드를 지원하기 위해 사용자 앱 전체에 타입 주석을 새로 요구하지 않는다. 동적 `CallArgs`는 기존 strict 경로의 최대 12개 고정 슬롯과 분리해 가변 arity·keyword를 처리한다. 클래스·모듈·callable의 변경을 관측할 수 있는 직접 호출 특수화에는 변경 검증과 동적 native 호출 경로가 필요하다. Python 3.14의 annotationlib·지연 annotation·ForwardRef·future annotations·wrapped signature는 평가 시점과 오류까지 차등 검사한다. Annotated metadata·GenericAlias 등 typing의 런타임 객체와 부작용도 구현 범위다. [annotationlib](https://docs.python.org/3.14/library/annotationlib.html)
3. **메모리.** 동적 호환 객체의 순환을 허용·회수하는 수집 경로와 weakref·finalizer를 설계한다. 기존 graph 추적을 활용하되 기존 강순환 거부를 수집기로 간주하지 않는다. 전역·native handle·callback·중단 task·보류 오류·반환값의 root와 스레드 경계를 포함하고, 잠금 중 사용자 정리 코드를 실행하지 않는 원칙을 지킨다. strict↔compat 객체의 교차 순환·객체 동일성·대여 수명도 검사한다. handle/root ABI는 H02에서 먼저 정하고, H03 모델·registry와 H04 수집기는 공동 gate를 통과한다.
4. **네이티브 확장.** Pydantic Rust 코어도 PyO3/Python 객체 API에 의존하므로 기존 artifact를 단순 링크하지 않는다. 고정한 코어의 검증·직렬화 로직을 자체 값·예외·callback ABI에 연결하는 포팅을 우선 조사한다. 필요한 C-API 호환층과의 비용·의미 범위를 H01에서 비교해 결정하고 fork·업데이트·라이선스 유지 비용을 기록한다. SQLite·PostgreSQL·암호화 등 필수 확장도 같은 방식으로 분류한다. CPython 내장은 native-only 완료 경로로 사용하지 않는다.
5. **async와 스레드.** 현재 Rc 기반 coroutine을 무조건 Send로 취급하지 않는다. Tokio local 실행과 I/O reactor 연결, request ContextVar, AnyIO cancellation/task group, sync/async adapter, DB thread affinity를 구현한다. 첫 서버는 검증 가능한 단일 framework worker부터 시작해 독립 worker로 확장한다. 제한된 executor만으로 객체의 thread safety가 해결되지는 않으므로, sync handler·Depends·Django bridge가 공유하는 Request·registry·callback 환경의 handle·접근 동기화·소유권과 반환/오류 경계를 H01에서 검증한다. Rc를 unsafe Send로 만들거나 deepcopy로 동일성·변경 관측을 바꾸지 않는다. 취소 불가능한 실행 중 blocking 작업을 강제로 취소했다고 보고하지 않는다. shutdown deadline과 미종료 작업을 관측한다. [Tokio local task](https://docs.rs/tokio/latest/tokio/task/fn.spawn_local.html), [blocking 작업의 종료 제한](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html)
6. **SDK 확장.** 기존 schema 1은 유지하고 새 계약을 버전으로 구분한다. optional/default/keyword-only 인자, 속성, buffer·동적 값·async 작업·callback 수명·오류를 표현하고 입력 평가 순서를 보존한다. 이미 구현한 Python 함수의 기본·가변·키워드 인자 처리는 재사용한다. 모든 위치에 동일 기능을 처음부터 다시 구현하지 않는다.
7. **배포할 모듈과 자원.** 설정 문자열로 고르는 앱·backend·middleware와 template/static/migration·package metadata를 빌드 manifest에 포함하고 실행 시 registry에서 선택한다. import 초기화·부작용·실패·재시도 의미를 유지한다. 임의의 새 Python 소스, eval/exec나 동적 코드 생성이 요구되는 경로는 H00에서 실제 사용 지점을 수집해 AOT 처리 또는 의미를 보존하는 native 대체를 설계한다. 빌드되지 않은 신규 코드가 필요하면 재빌드 요구를 명시하고, 남은 동적 코드 실행 제약을 전체 호환으로 숨기지 않는다.
8. **일반 객체 프로토콜.** 동기·비동기 iterator, `__getitem__`·속성 탐색·`__call__`·truth/len/contains, 비교·hash·산술·반사/증분·bitwise 연산과 context manager의 Python dispatch 순서를 구현한다. subclass 우선순위·`NotImplemented`·예외·descriptor 부작용을 보존한다. Django QuerySet 순회와 Q/F 표현식이 이 경로를 실제 사용하는지 검증한다. 기존 정적 몇 개의 객체 프로토콜 지원만으로 일반 dispatch 완료를 표시하지 않는다.
9. **구조화된 동시성의 예외.** ExceptionGroup·BaseExceptionGroup·`except*`를 구현한다. 중첩 group 분할, 일부 처리 후 나머지 재전파, 취소·정리 중 복수 오류, cause/traceback을 H03/H05에서 검사한다. AnyIO task group의 실패를 단일 오류 하나로 축약하지 않는다. [AnyIO 복수 오류](https://anyio.readthedocs.io/en/stable/tasks.html#handling-multiple-errors-in-a-task-group)

### 12.5 작업과 완료 기준

| 단계 | 구현·조사할 내용 | 완료 기준 |
|---|---|---|
| H00 기준 고정 | framework·Python·Rust·DB 버전 lock, 실제 import/동적 기능/확장 모듈/자원 목록, 원본 앱·upstream 검사 수집 | 정확한 소스·라이선스·해시와 지원/실패/미검증 표가 있고 CPython 기준 앱을 재현할 수 있음 |
| H01 고위험 경계 실험 | Pydantic native ABI, 동적 class·inspect/annotationlib, 실제 SQLite DB-API, !Send task·공유 객체의 sync worker 전달과 HTTP I/O 연결 실험 | CPython 없이 검증·오류·callback과 DB 영속성·비동기 wake·공유 동일성/변경/문맥의 안전한 실현 경로를 확인하고 구현 선택·남은 blocker를 기록. 실험 성공을 framework 전체 성공으로 표시하지 않음 |
| H02 값·호출 ABI | bytes/bytearray/buffer, 동적 Value·객체·혼합 dict, JSON·수치·문자열, 일반·SDK 인자 결합, 동적 callable | 값·동일성·공유·인자 평가/오류·binary round-trip의 차등 검사 통과. 기존 strict/i64 경계와 동적 Python 정수 경계가 명시됨 |
| H03 Python 객체·stdlib | decorator·metaclass·descriptor·class 생성, 일반 iterator·호출·속성·연산자 dispatch, inspect/annotationlib/typing/dataclasses, ExceptionGroup/except*, importlib·모듈 객체·설정·package 자원, 필요한 datetime/decimal/uuid/re 등 | H04와 함께 실제 framework 등록·모델 정의 코드의 메타데이터·부작용 순서·순환 수명을 대조. 지연 annotation·사용자 iterator·Q/F 연산·NotImplemented·중첩 예외 group 검사 통과. 동적 코드 생성별 처리와 미지원 사유가 추적됨 |
| H04 수집과 수명 | 순환 수집, weakref·finalizer, native·Task·예외·전역 root, thread 경계 | closure·model registry·요청 취소·실패·반복 실행의 순환과 재진입을 검사하고 도달 불가능 객체가 회수됨. 기존 graph/transfer 검사도 유지됨 |
| H05 I/O·async·SDK | reactor·타이머, network await/cancel/wake, ContextVar·AnyIO·asgiref 연결, local task·제한된 sync worker, SDK 새 schema | 요청 간 문맥 격리, timeout/disconnect/cancel/cleanup, thread-sensitive DB 호출과 callback 재진입 통과. 타이머마다 새 스레드를 만드는 현재 경로를 서버 기본 타이머로 사용하지 않음 |
| H06 HTTP·ASGI·WSGI | 실제 listener, request/response·중복 header·cookie·URL·bytes·multipart·stream·TLS, ASGI event/lifespan, WSGI iterable·close·예외 | loopback과 실제 컨테이너에서 binary/stream/upload/오류·backpressure 검증. 헤더·본문·정리 순서 보존, 시작 실패·진행 중 요청·종료 신호 처리 통과 |
| H07 Python HTTP API 연결 | 기본 HTTP facade, Requests GET/POST·Response·Session, urllib/http.client/http.server의 단계별 호환, 버전별 native import 등록 | 같은 Python 소스의 정상 응답·timeout·예외·redirect·인코딩·cookie·자원 해제가 기준과 일치. 동기·async와 부분/완료 범위를 별도로 표시 |
| H08 FastAPI 핵심 | Pydantic Python 부분·native 코어, Starlette·AnyIO 필수 경로, 원본 FastAPI/APIRouter, 모델·path/query/body·response model·OpenAPI | 소스를 전용 API로 고치지 않은 앱에서 정상·404·405·422·응답 필터링·`/openapi.json`이 CPython 기준과 일치 |
| H09 FastAPI 기능 확장 | Depends/cache/override/yield scope, lifespan·middleware·security·background, upload/forms·file·streaming/SSE·WebSocket·선택 의존성 | 수명·의존성 정리 event log, 예외·CORS·인증·OpenAPI, 느린 소비자·무한 stream 취소·WebSocket 종료 및 실제 framework 검사 통과 |
| H10 Django 초기화·DB·ORM | 실제 Django/asgiref/sqlparse, settings·앱 registry·ModelBase·descriptor·signal, SQLite native DB-API, QuerySet·관계·SQL | `django.setup()`·모델 메타데이터가 일치하고 실제 파일 DB CRUD·재시작 영속성·lazy 평가·query count·관계 조회 통과 |
| H11 Django 웹·이행·트랜잭션 | 실제 WSGI/ASGI app, URL/reverse·middleware·오류/stream, atomic/savepoint/on_commit, schema editor·migration graph·historical model·RunPython | middleware 순서·요청 격리, 빈/기존 DB의 migration·rollback·실패 복구와 트랜잭션 의미를 실제 DB로 대조 |
| H12 Django 기능 확장 | templates/forms/CSRF, auth/session/permissions/contenttypes/messages, admin·관리 명령·static·파일·cache/email/i18n/timezone, PostgreSQL와 나머지 DB·선정 외부 앱 | 관리자 로그인부터 모델 CRUD·권한까지 실제 HTTP+DB로 검증. backend·컴포넌트별 upstream 검사와 미구현 표 유지. 공식 나머지 backend를 SQLite 성공으로 완료 처리하지 않음 |
| H13 플랫폼·빌드·이미지 | host/target·툴체인·SDK 빌드 경로 일반화, Linux x86_64 GNU 우선, Windows 유지, app entry/설정/자원 CLI, 멀티 스테이지 Dockerfile·이미지 검사 | Windows와 Linux에서 같은 앱·lock으로 빌드. 개발 도구 없는 실제 이미지에서 native 서버 실행·DB 영속성·health/readiness·graceful shutdown·재시작 통과 |
| H14 통합·성능·출시 | 두 원본 앱의 기능/보안 동작·장시간 부하·메모리·기존 10종 성능, 버전/OS/DB 행렬, 배포 문서 | 아래 최종 판정표와 실패·제외 사유·원자료가 갖춰졌으며 필수 경로를 skip해 완료 처리하지 않음 |

H13의 Linux 빌드 기반은 H01 이후 공통 작업과 병렬로 시작한다. H02~H06의 계약이 정해지면 Pydantic/FastAPI 경로와 Django/DB 경로를 분담한다. HTTP 클라이언트는 공통 bytes/SDK/I/O 계약 이후 별도 작업으로 병렬화한다. 공유 ABI를 각 작업자가 임의로 다르게 구현하지 않도록 타입·오류·취소·버전 계약부터 동결한다.

H02에서 GC handle/root 계약을 먼저 정한 뒤 H03 객체 모델과 H04 수집을 병렬로 구현하고 실제 framework 초기화의 완료 판정은 공동으로 내린다. H05의 structured concurrency는 H03의 ExceptionGroup/except*와 함께 검증한다. H01의 원형 실험은 이 전체 완료 판정을 대신하지 않는다.

H01에서는 런타임 값에 의존하는 annotation 평가와 동적 코드 생성의 실제 사용 사례도 실행해 본다. AOT나 native 대체가 성립하지 않는 경로는 실행 방식을 결정할 때까지 blocker로 유지한다. 사용 지점 목록만 수집한 상태를 모든 입력의 의미 보존 증거로 삼지 않는다.

### 12.6 FastAPI 검증 범위

- 원본 `FastAPI`, `APIRouter`, include/mount·라우팅 순서, path/query/header/cookie/body, Request/Response, HTTPException·validation handler를 검증한다. Pydantic의 nested/union/alias/default·strict/coercion·custom validator/serializer·재귀 모델·오류 위치와 response filtering을 검사한다.
- Depends의 중첩·cache·override와 sync/async·yield 정리를 event log로 대조한다. 고정 버전에서 제공하는 function/request/lifespan scope와 하위 의존성 제약까지 확인한다. [의존성](https://fastapi.tiangolo.com/tutorial/dependencies/), [yield 정리](https://fastapi.tiangolo.com/tutorial/dependencies/dependencies-with-yield/), [lifespan](https://fastapi.tiangolo.com/advanced/lifespan/)
- `/openapi.json`, docs·schema, CORS·예외 middleware, 인증·보안 scope·cookie, sync thread pool·background 실행 순서, request ContextVar를 검사한다. JWT·비밀번호·템플릿·email·파일 등 선택 기능은 실제 사용 패키지까지 lock과 상태표에 포함한다.
- 업로드·파일·SSE·streaming은 첫 chunk부터 점진적으로 전달되어야 한다. WebSocket은 handshake·subprotocol·text/bytes·Depends·disconnect·close와 자원 정리를 실제 연결로 검사한다. [streaming](https://fastapi.tiangolo.com/advanced/custom-response/#streamingresponse), [WebSocket](https://fastapi.tiangolo.com/advanced/websockets/)
- Pydantic native 포팅은 원본의 model/core schema·오류·callback 의미를 비교한다. Python extension을 링크할 수 있다는 가정만으로 통과시키지 않는다. [Pydantic 구조](https://pydantic.dev/docs/validation/latest/internals/architecture/), [코어 소스](https://github.com/pydantic/pydantic-core)

### 12.7 Django 검증 범위

- `DJANGO_SETTINGS_MODULE`, 앱→모델→ready 초기화, registry·ModelBase·`_meta`·field/관계 descriptor·signal·상속 모델을 검증한다. [앱 초기화](https://docs.djangoproject.com/en/6.1/ref/applications/#how-applications-are-loaded), [ModelBase](https://raw.githubusercontent.com/django/django/6.1.4/django/db/models/base.py)
- SQLite는 실제 native DB-API를 제공하고 Django가 등록하는 SQL 함수·aggregate·매개변수·타입 변환·오류·thread affinity까지 검사한다. QuerySet은 구성·평가·cache·재평가 시점과 query count, Q/F·join·prefetch·집계·raw SQL을 대조한다. [SQLite backend](https://raw.githubusercontent.com/django/django/6.1.4/django/db/backends/sqlite3/base.py), [lazy QuerySet](https://docs.djangoproject.com/en/6.1/topics/db/queries/#querysets-are-lazy)
- atomic·savepoint·on_commit·실패 복구, migration graph·historical models·RunPython·schema 변경을 검사한다. 이미 작성한 migration을 앱과 함께 컴파일해 배포 시 `migrate`할 수 있게 한다. 개발 시 `makemigrations`가 새 Python 소스를 생성한 뒤에는 그 코드를 포함하는 재빌드 경계를 명시한다. 임의의 신규 migration 소스를 기존 AOT 실행 파일이 자동 실행한다고 약속하지 않는다. [트랜잭션](https://docs.djangoproject.com/en/6.1/topics/db/transactions/), [historical models](https://docs.djangoproject.com/en/6.1/topics/migrations/#historical-models)
- sync/async 전환에서 연결·transaction·ContextVar·thread-sensitive 호출을 보존한다. 기준 Django가 지원하지 않는 async transaction 의미를 임의로 추가하지 않는다. [async ORM 경계](https://docs.djangoproject.com/en/6.1/topics/async/#queries-the-orm)
- 원본 WSGI/ASGI 앱을 통해 middleware 진입/반환·예외·short circuit, streaming close·disconnect·쿠키·본문을 비교한다. templates·forms·CSRF·auth·sessions·permissions·admin·관리 명령을 실제 앱과 DB에서 검증한다. [WSGI](https://docs.djangoproject.com/en/6.1/howto/deployment/wsgi/), [ASGI](https://docs.djangoproject.com/en/6.1/howto/deployment/asgi/)
- Django DTL의 token/Node 해석과 Jinja2의 Python 코드 생성·compile/exec는 별도 상태로 검증한다. Jinja2는 precompiled template·자원 포함 경로와 runtime `from_string`의 native 처리 계획을 구분하고 남은 제한을 공개한다. [Django template 구현](https://raw.githubusercontent.com/django/django/6.1.4/django/template/base.py), [Jinja2 구현](https://raw.githubusercontent.com/pallets/jinja/3.1.6/src/jinja2/environment.py)
- 관리 명령은 custom command 발견·실행, `makemigrations`·`migrate`·`check`·`collectstatic`을 명시적으로 검사한다. `runserver`는 개발 환경의 재빌드·재시작 경로이며 production은 H06 서버를 사용한다. 대화형 `shell`·외부 DB client의 `dbshell` 등 추가 동적 실행 의존성은 별도 미완료 항목으로 추적한다.
- PostgreSQL의 driver도 Python binary extension 의존성을 분리해 native DB-API에 연결한다. 나머지 공식 DB·캐시·email·i18n·외부 앱의 필요 기능은 공개 상태표에서 계속 추적한다. [DB 요구사항](https://docs.djangoproject.com/en/6.1/ref/databases/), [Psycopg 설치 방식](https://www.psycopg.org/psycopg3/docs/basic/install.html)

### 12.8 검사와 성능 비교

검사는 세 층으로 구성한다. 첫째, 값·호출·객체·수명·ASGI/WSGI 이벤트를 단위·차등 검사한다. 둘째, 같은 원본 앱을 CPython 기준 서버와 native 서버로 실행해 상태·헤더·본문·DB 상태·event log를 비교한다. 셋째, 외부 부하 생성기와 실제 이미지에서 동시 요청·오류·종료·재시작·장시간 메모리를 검사한다. Python 테스트 드라이버 사용은 허용하지만 native 서버 프로세스가 Python을 호출해서는 안 된다.

ASGI event harness로 lifespan·body chunk·disconnect·cancel을 직접 공급하고 실제 소켓 검사도 수행한다. Python HTTPX의 ASGITransport는 native 프로세스 자체를 앱 callable로 실행하지 않으며 lifespan도 별도로 처리해야 하므로, 이를 native 네트워크 검증의 대체물로 사용하지 않는다. [HTTPX transport](https://www.python-httpx.org/advanced/transports/#asgi-startup-and-shutdown), [FastAPI async 검사](https://fastapi.tiangolo.com/advanced/async-tests/)

기준 앱은 다음 두 개를 필수로 둔다.

| 앱 | 반드시 포함할 기능 |
|---|---|
| FastAPI 서비스 | 원본 decorator·Pydantic 모델·Depends/yield·인증·OpenAPI·DB 접근·background·upload·stream·WebSocket·lifespan |
| Django 서비스 | settings·앱/모델 registry·실제 DB·관계 ORM·migration·atomic·template/form/CSRF·로그인/세션·middleware·admin·관리 명령 |

새 HTTP 성능 케이스는 아래 10종으로 고정한다. 입력 크기·응답 checksum·DB fixture·동시 접속 수·부하율·worker 수·프로토콜·TLS·지속 시간을 manifest로 기록한다.

| 번호 | 케이스 | 기본 입력 제안 |
|---|---|---|
| B01 | health/text 응답 | 고정 16-byte 본문 |
| B02 | JSON 직렬화 | 고정 1 KiB 응답 |
| B03 | JSON 입력 검증·오류 | nested 1 KiB 정상/실패 corpus |
| B04 | path/query·의존성·middleware | 고정 분기와 호출 event log |
| B05 | CPU 계산 endpoint | 기존 정수 계산 kernel과 결과 검증 |
| B06 | async upstream I/O | 제어 가능한 로컬 upstream·10 ms 대기 |
| B07 | DB 조회 | 고정 데이터·SQLite/PostgreSQL별 별도 실행 |
| B08 | DB 변경·트랜잭션 | 고정 CRUD와 rollback corpus |
| B09 | streaming | 1 MiB·64 KiB chunk와 느린 소비자 |
| B10 | multipart upload | 1 MiB binary·본문 hash 검증 |

각 framework에서 CPython 원본 앱과 native 앱을 같은 기능·데이터로 비교한다. CPython 3.15 JIT 비교는 해당 lock이 실제 지원될 때 별도 모드로 켜고 런타임 상태를 확인한다. PyPy는 의존성·확장이 실행 가능한 조합만 측정하고 미지원은 표시한다. Rust 기준은 같은 검증·직렬화·DB 동작을 수행하는 구현으로 두고, 단순 raw HTTP 상한은 별도 행으로 표시한다.

성능은 예비 실행 후 측정 조건을 동결한다. 초기 프로토콜 제안은 30초 준비·60초 측정·독립 5회이며 부하 생성기가 병목인지 먼저 확인한다. RPS, p50/p95/p99, 오류율, CPU, 프로세스 peak/RSS·시간별 메모리, 시작 시간·빌드 시간·이미지 크기를 보존한다. DB·GC·페이지 cache와 연결 재사용 조건을 명시하고, HTTP 커널과 DB 대기·네트워크 한계를 혼합해 언어 전체 성능으로 일반화하지 않는다.

기존 10종 계산 벤치마크는 새 HTTP 벤치마크와 별도로 유지한다. 새 compiler·runtime의 실제 바이너리를 보존한 직전 기준선과 같은 실행에서 비교한다. 이미 관측된 재귀·행렬 성능 증가도 추적하며, framework 호환 기능을 추가했다는 이유로 기존 성능 검증을 생략하지 않는다. 추가 메모리나 성능 손실은 원자료와 함께 명시한다.

### 12.9 서버 배포와 최종 완료 판정

빌드는 고정한 툴체인의 builder 단계에서 수행하고, runtime 이미지에는 실행 파일·필요한 OS/native 의존성·인증서·설정·자원만 포함한다. GNU Linux의 libc 등 실제 동적 의존성을 검사하기 전에는 scratch 이미지나 완전 정적 실행을 가정하지 않는다. 원본 라이선스와 native 포팅의 변경 출처를 배포물에 포함한다. [멀티 스테이지 빌드](https://docs.docker.com/build/building/multi-stage/)

- [ ] H00의 버전·의존성·API·검사 manifest와 lock이 재현 가능하다.
- [ ] H01의 native 확장·동적 객체·DB·async 연결 실험과 구현 선택에 근거가 있다.
- [ ] 기존 strict 동작과 framework compatibility 동작이 명세·경계 검사로 구분된다.
- [ ] 실제 원본 FastAPI 앱과 선택한 필수 upstream 검사·확장 기능이 통과한다.
- [ ] 실제 원본 Django 앱과 ORM·이행·트랜잭션·인증·템플릿·admin 및 필수 upstream 검사가 통과한다.
- [ ] ASGI·WSGI·bytes·stream·disconnect·취소·수명·thread affinity를 검증했다.
- [ ] 실제 SQLite/PostgreSQL 데이터와 재시작·rollback·migration 결과를 검사했다.
- [ ] 미구현 DB·선택 패키지·동적 코드 경로와 버전 제한을 지원표에 공개했다.
- [ ] 기존 전체 회귀와 계산 10종, HTTP 10종의 속도·메모리 결과를 보존했다.
- [ ] CPython·libpython·Python 자식 프로세스·Rust 개발 도구 없이 실제 목표 이미지에서 실행했다.
- [ ] Linux와 Windows의 배포·시작 실패·health/readiness·종료 신호·진행 중 요청 정리·재시작을 검증했다.
- [ ] 별도 실제 서버 환경에서 외부 요청·부하·장시간 실행을 검증했고 개발 호스트 검사와 구분했다.

필수 기능의 미지원이나 실패가 남으면 해당 단계와 지원표를 미완료로 유지한다. 구현 일정은 H00~H01에서 실제 의존성·native 포팅 난도를 확인한 뒤 산정한다. 현재 크기를 확인하지 않은 채 며칠 또는 한 번의 구현으로 전체 framework 호환이 끝난다고 약속하지 않는다. 첫 착수 작업은 H00의 기준 앱·의존성 lock·검사 목록과 H01의 고위험 경계 실험이다.

# Python2LLVM

Python2LLVM은 정적으로 분석할 수 있는 Python 부분집합을 위한 AOT 컴파일러입니다. 지원되는 CLI 프로그램과 FastAPI 애플리케이션을 CPython 없이 실행할 수 있는 Linux x86-64 실행 파일로 빌드합니다.

현재 공개 버전과 공식 개발 기준선은 `v1.4.0`입니다. 승인된 설치본의 명령명은 `pyrustc`, 프로젝트 설정 파일명은 `pyrustc.toml`입니다.

타입과 호출 대상, 객체의 수명과 저장 방식을 빌드 시점에 분석합니다. 서비스 로직을 Python으로 작성하면서 같은 일을 하는 Rust 프로그램에 가까운 실행 비용을 얻는 것이 목표입니다.

[빠른 시작](#빠른-시작) · [개요](#개요) · [저장소 구조](#저장소-구조) · [성능](#성능) · [English](../README.md)

## 목표

- 지원하는 프로그램의 평가 순서, 오류, 공유 상태 변경과 자원 정리를 보존합니다.
- 정적 분석으로 확인한 타입과 값의 수명을 사용해 런타임 할당과 동적 호출 비용을 줄입니다.
- 다중 모듈 CLI와 FastAPI 서비스처럼 여러 기능이 함께 동작하는 프로그램에서 확인합니다.

## 개요

| 프로파일 | 컴파일 및 실행 경로 |
| --- | --- |
| **Native** | HIR과 MIR에서 타입 및 제어 흐름을 분석합니다. VerifiedMir가 타입·소유권·수명·저장 표현의 불변 조건을 검사하고 백엔드가 LLVM 오브젝트를 직접 생성합니다. |
| **Hybrid** | 동적 실행 지원이 필요한 일부 Python 동작을 기존 Rust 드라이버와 호환 런타임으로 처리합니다. |

`Python 소스 → HIR → MIR → VerifiedMir → LLVM → ELF`

Native 서비스는 생성된 콜백을 사전 빌드된 HTTP 전송 호스트와 링크합니다. 생성 코드는 지원되는 앱 실행과 자원 정리를 맡고, 호스트는 연결과 부분 I/O를 처리하며 중단·취소·응답 게시를 조율합니다. [아키텍처](design/architecture.md) · [FastAPI 요청 실행 설계](design/fastapi.md)

v1.1.0은 다중 모듈 FastAPI의 라우트·모델·의존성·공유 상태를 분석해 공통 HTTP 호스트에 연결합니다. 기본 `preserve` 정책과 명시적 `sequential` 정책의 적용 범위는 호환성 가이드에 있습니다. [지원 범위](guides/compatibility.md#generalized-native-services) · [출시 기록](../archive/releases/v1.1.0/official-release.md)

v1.2.0은 로컬 네임스페이스 패키지, 제한된 FastAPI lifespan, 함수 및 요청 범위의 단일 yield 의존성을 지원합니다. 공통 Native HTTP 호스트에 ThinLTO를 적용했습니다. [v1.2.0 출시 기록](../archive/releases/v1.2.0/official-release.md)

v1.3.0은 잠금된 순수 Python 의존성과 혼합 숫자 비교 지원을 확대했습니다. 정적으로 해석한 중첩 async 함수의 다중 중단·재개와 명시적 외부 IPv4 바인딩을 지원합니다. [v1.3.0 출시 기록](../archive/releases/v1.3.0/official-release.md)

v1.4.0은 Native 서비스의 비동기 타이머, 제한된 IPv4 TCP 교환, PostgreSQL 연동을 지원합니다. PostgreSQL은 신뢰된 네트워크에서 명시적으로 비TLS 연결을 사용합니다. 검증 대상은 Debian 12 x86-64이며, 생성된 PostgreSQL ELF에는 `GLIBC_ABI_DT_RELR`를 제공하는 로더가 필요합니다. [v1.4.0 출시 기록](../archive/releases/v1.4.0/official-release.md)

## 저장소 구조

| 경로 | 역할 |
| --- | --- |
| [`crates/`](../crates/) | Native·Hybrid 컴파일러, 런타임, HTTP 전송과 웹 호환 계층 |
| [`tools/`](../tools/) | 빌드, 설치, 패키징 및 기본 실행 검증 |
| [`third-party/`](../third-party/) · [`archive/`](../archive/) | 제3자 고지와 과거 설계·실험·릴리스 기록 |
| [`examples/`](../examples/) · [`benchmarks/`](../benchmarks/) | 실행 예제와 기준 워크로드 |

## 빠른 시작

[설치 가이드](guides/getting-started.md)에 따라 Debian 12 x86-64에서 v1.4.0 배포본을 설치합니다. 저장소 루트에서 다음을 실행합니다.

```sh
cd examples/hello
pyrustc build --project pyrustc.toml -o hello
./hello
```

출력은 `42`입니다. 저장소 루트에서 다시 시작해 [주문 서비스](../examples/order-service/)를 실행합니다.

```sh
cd examples/order-service
pyrustc build --project pyrustc.toml -o order-service
./order-service --listen 127.0.0.1:8000
```

다른 터미널에서 `curl -fsS http://127.0.0.1:8000/health`로 응답을 확인합니다. [재고 서비스](../examples/inventory-service/)는 앱 팩토리와 조회·예약 사이의 공유 상태를 보여 줍니다.

## 성능

v1.4.0은 전체 정량 80/80을 통과했으며 성능 예외는 0건입니다. Native·Hybrid 오프라인 복원에서 ELF 16/16이 일치했고, PostgreSQL 30분 안정성 시험에서 921,600건을 예상 밖 오류 없이 처리했습니다. [최종 검증](benchmarks/evidence/v1.4.0/r1/final/README.md)

v1.3.0은 루프백 Rust 상대 44/44, 외부 IPv4 Rust 상대 12/12, v1.2.0 상대 회귀 20/20을 통과했습니다. 성능 예외는 0건이며 30분 안정성 시험 4건에서 총 3,686,400건의 요청을 예상 밖 오류 없이 처리했습니다. [최종 검증](benchmarks/v1.3.0-r1.md)

v1.2.0은 성능 예외 없이 Rust 대비 정량 44/44, 기존 APP 정량 36/36, v1.1.0 상대 회귀 20/20을 통과했습니다. A8-A와 A8-B의 CPU 효율은 95% 신뢰구간 기준 각각 90.97–91.63%, 94.06–94.57%입니다. [최종 검증](benchmarks/v1.2.0-r1-s01.md)

v1.1.0은 기존 APP 정량 36/36과 v1.0.0 상대 회귀 20/20을 통과했습니다. Rust 대비 전체 정량은 42/44 통과이며 A8-A·A8-B CPU는 미확정 판정과 v1.1.0 한정 출시 예외를 유지합니다. [출시 판정](../archive/releases/v1.1.0/official-release.md)

v1.0.0(V180-r1)은 동일한 요청과 상태 계약을 구현한 Rust 대조군을 상대로 9개 워크로드의 CPU·최대 RSS·p95·처리량 게이트 36개를 통과했습니다. [측정 결과와 재현 방법](benchmarks/README.md)

## 한계

- Native는 정적으로 분석할 수 있는 타입과 구문을 지원하며 정수 저장 표현은 signed i64입니다.
- FastAPI 지원 범위는 검증된 선언, 모델, 초기화, 핸들러 구조에 한정합니다. 범용 CPython C 확장 호환성은 현재 지원 범위 밖입니다.
- 승인된 배포 환경은 Debian 12 Linux x86-64입니다.
- VerifiedMir의 보장 범위는 내부 표현의 불변 조건 검사입니다. 컴파일러·백엔드·런타임 전체의 형식적 정확성은 이 검사의 범위 밖입니다. [상세 호환성](guides/compatibility.md)

## 후속 과제

더 다양한 FastAPI 앱 구조를 지원하면서 원본의 요청과 정리 의미론을 보존하는 방법, Native 언어 지원 확대, Hybrid 실행 비용과 진단 개선이 남아 있습니다. [로드맵](ROADMAP.md)

## 기여와 라이선스

컴파일러나 런타임 문제를 공유할 때는 재현에 필요한 작은 Python 프로그램, 빌드 프로파일과 명령, 기대 동작과 실제 동작을 포함해 주세요. [기여 안내](../.github/CONTRIBUTING.md)

Python2LLVM의 원본 코드·문서·예제는 [MIT 라이선스](../LICENSE)를 따릅니다. 저작권자는 shinYEB이며 고지 연도는 2026년입니다. 배포에 포함된 제3자 자료에는 각각의 업스트림 라이선스가 적용됩니다. [제3자 고지](../third-party/NOTICES.md)

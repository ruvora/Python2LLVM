> Historical README for the V169-era toolchain. For the current product guide, see [pyrustc](../../../README.md).

# pyrustc

pyrustc는 Python 소스를 Windows·Linux x86-64 네이티브 실행 파일로 만드는 실험용 AOT 컴파일러다. Python AST에서 메모리상 Rust AST를 구성하고 rustc의 타입 검사, MIR, LLVM, 링커를 사용한다. 생성된 프로그램은 Rust로 구현한 런타임을 링크해 CPython 설치 없이 실행한다.

| 컴파일 경로 | 용도 |
| --- | --- |
| 기본 경로 | 타입을 명시한 Python 부분집합을 컴파일한다. 타입 특수화, 공유 자료구조, 네이티브 스레드와 Rust 기반 `pyrustc.http` SDK를 지원한다. |
| `--compat-native` | Python의 동적 객체, 예외, 모듈과 호출 규칙을 별도 런타임에서 처리한다. 고정한 원본 FastAPI·Django 참조 앱의 Linux 실행을 검증했다. |

웹 성능 목표는 동등한 요청을 처리하는 직접 작성 Rust 서버 수준이다. 타입 기반 HTTP 벤치마크는 같은 SDK를 사용하는 Rust 서버와 직접 Hyper 서버를 모두 기준으로 삼는다. [측정 방법](../benchmarks/web/README.md#타입-기반-http와-rust-비교

Linux 단일 CPU에서 연결을 재사용한 세 작업의 처리량은 같은 SDK를 쓰는 Rust의 **95~99%**, 직접 Hyper의 **85~87%**였다. 64KiB echo는 **12,785 → 15,771 req/s**로 개선됐다. [실험 기록](../experiments/EXPERIMENTS.md#타입-기반-http-서버와-rust-비교

## 빠른 시작

Linux x86-64 독립 네이티브 컴파일러의 공식 개발 기준선은 **V169 r15**다. 승인된 컴파일러와 소스, 계측 원자료, 오프라인 재빌드 및 실행 동등성 결과를 보존했다. [V169 릴리스와 오프라인 복원 기록](architecture-design-v169/07-offline-restore.md

### Windows x86-64

PowerShell 7에서 고정 Rust nightly와 컴파일러 구성요소를 설치한 뒤 예제를 실행한다.

```powershell
.\scripts\setup.ps1
.\scripts\cargo.ps1 run --locked -p pyrustc -- run examples/choose_max.py
.\scripts\cargo.ps1 test --workspace --locked
```

### Linux 컨테이너

Docker의 Linux/amd64 빌드에서 기본 HTTP SDK 예제를 네이티브 이미지로 만든다. 서버를 실행한 상태에서 다른 터미널에서 `curl -fsS http://127.0.0.1:8080/health`를 실행하면 `native-http-ready`를 반환한다.

```sh
docker build --platform linux/amd64 --target runtime \
  --build-arg PYRUSTC_INPUT=examples/web_native.py -t pyrustc-http:local .
docker run --rm -p 127.0.0.1:8080:8080 pyrustc-http:local
```

Windows MSVC 타깃, Linux 직접 빌드, HTTP·SQLite 검사, CPython 기준 실행, 벤치마크의 환경과 명령은 [재현 가이드](../docs/REPRODUCING.md에 있다.

## CLI

```text
pyrustc check examples/choose_max.py
pyrustc build examples/choose_max.py -O -o dist/choose_max.exe
pyrustc run examples/generics.py
pyrustc inspect examples/choose_max.py --emit typed-ir
pyrustc inspect examples/choose_max.py --emit mir -o dist/choose_max.mir
```

타입 기반 경로에서 `pyrustc check app.py --strict-ownership`을 사용하면 컨테이너의 공유와 반환 경계를 검사한다. 지역 컨테이너는 수명이 확인될 때 Rust 소유 값으로 생성한다. 공유와 소유권 전달은 `typing.Annotated`에 표시한다. [선택 소유권 검사](../../../docs/design/language-spec.md#선택-소유권-검사

소스에서 실행할 때는 Windows에서 `.\scripts\cargo.ps1 run --locked -p pyrustc --`, Linux에서 `sh scripts/cargo.sh run --locked -p pyrustc --` 뒤에 하위 명령을 붙인다. LLVM IR도 `inspect --emit llvm-ir`로 출력할 수 있다. [언어 계약](../../../docs/design/language-spec.md

## 검증 결과

FastAPI 0.167.0과 Django 6.1.4의 원본 참조 앱을 각각 네이티브 ELF로 빌드해 로컬 Linux 컨테이너에서 TCP 요청을 보냈다. 두 이미지 모두 비루트 프로세스로 실행했고 정상 종료했다. 응답의 상태 코드와 본문 SHA-256을 CPython 3.14.8 기준과 대조했다.

| 참조 앱 | 응답 일치 | 확인한 동작 |
| --- | ---: | --- |
| FastAPI V142 | **8/8** | 라우팅, Pydantic 모델과 422 응답, 스트리밍, 중복 `Set-Cookie`, OpenAPI |
| Django V137 | **4/4** | 헬스 체크, 404, SQLite ORM 조회, 템플릿 렌더링 |

FastAPI의 OpenAPI 본문 5,206바이트는 CPython 기준 파일과 같았다. Django의 읽기 전용 SQLite 파일은 실행 전후 SHA-256이 같았다. 이 결과는 두 버전의 참조 앱과 표에 기록한 요청에 적용된다. 업스트림 전체 테스트, 임의의 PyPI 패키지와 C 확장, 운영 부하 검증은 별도 범위다. [실험 기록](../experiments/EXPERIMENTS.md

같은 FastAPI 원본 모듈 384개를 사용한 Linux 빌드에서 컴파일 구간은 **872.64초에서 676.53초로 22.5% 단축**됐다. Rust 컴파일러의 최대 관측 RSS는 **2,963MB에서 2,361MB로 20.3% 감소**했다. Windows의 별도 10종 런타임 실험에서는 공유 리스트의 warm 중앙값이 **3.622ms에서 0.260ms**로 줄었으며, 일부 케이스에서는 시간이 늘었다. 전체 표와 측정 조건은 [실험 기록](../docs/EXPERIMENTS.md에 있다.

Linux 서버 재측정에서 힙 수거, Unicode 키 조회, 객체 저장 구조를 개선한 pyrustc 디버그 이미지의 동시 요청 4개 처리량은 이전 이미지 대비 **1.25~2.11배**였다. 최대 RSS는 FastAPI에서 **30.0%**, Django에서 **20.9%** 줄었다. 비교한 6개 요청에서 CPython 처리량은 여전히 더 높았고 두 서버의 최대 RSS도 더 낮았다. [서버 재측정 데이터](../docs/evidence/web-server-optimization.json

FastAPI V142는 런타임 라이브러리만 릴리스로 컴파일하고 수거 경로를 추가로 개선했다. 헬스 체크는 동시 요청 4개에서 **25.89 req/s**, 최대 RSS는 **1,586.96MiB**였다. 같은 조건에서 CPython은 **1,566.39 req/s**, **51.66MiB**였다. [릴리스 런타임 측정 데이터](../docs/evidence/web-server-release-runtime.json

## 문서

- [기술 백서](../docs/WHITEPAPER.md에서 컴파일 구조와 두 런타임의 의미 계약, 웹 호환성 실험의 근거를 설명한다.
- [실험 기록](../docs/EXPERIMENTS.md에 실행·메모리 벤치마크, TCP 검증, 컴파일 시간 비교와 요약 데이터를 모았다.
- [재현 가이드](../docs/REPRODUCING.md에서 소스 빌드, 기준 실험, 기존 이미지 검증 및 공개 저장소의 파일 구성을 확인할 수 있다.
- [언어 계약](../LANGUAGE_SPEC.md과 [로드맵](../ROADMAP.md에 세부 기능과 검증 범위를 기록한다.
- [Rust SDK 예제](../sdk-example/README.md와 [통합 예제](../examples/integration/README.md는 정적 SDK 링크, 소유 버퍼, 콜백, 스레드, 예외와 비동기 기능을 보여 준다.

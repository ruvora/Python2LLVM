# 재현 가이드

이 문서는 저장소 루트에서 실행하는 명령을 기준으로 한다. 공개된 실험 요약과 네이티브 검증 범위는 [실험 기록](EXPERIMENTS.md)에 있다.

## 컴파일러와 샘플

Windows x86-64에서는 PowerShell 7과 `scripts/setup.ps1`을 사용한다. Linux x86-64에서는 Rustup으로 같은 날짜의 Linux 툴체인을 설치한다. Rust 컴파일러 구성요소는 빌드에 필요하다. 생성된 앱은 자체 네이티브 런타임을 링크한다.

```sh
rustup toolchain install nightly-2026-12-03 --profile minimal \
  --component rustc-dev --component llvm-tools --component rust-src --component rustfmt
sh scripts/cargo.sh run --locked -p pyrustc -- run examples/choose_max.py
sh scripts/cargo.sh test --workspace --locked
```

Windows GNU 호스트에서 MSVC 바이너리를 만들려면 아래와 같이 SDK를 준비한다. 기존 SDK를 사용할 때는 `PYRUSTC_MSVC_SDK`에 winsysroot 경로를 지정한다.

```powershell
.\scripts\setup.ps1 -Msvc
.\scripts\cargo.ps1 run --locked -p pyrustc -- build examples/choose_max.py --target x86_64-pc-windows-msvc -O -o dist/choose_max_msvc.exe
.\scripts\verify-deployment.ps1 -Executable dist/choose_max_msvc.exe -ExpectedOutput 7
```

## Linux 컨테이너 검사

최상위 Dockerfile의 `verify`는 기본 경로, `compat-verify`는 호환 런타임 예제, `compat-server-verify`는 기본 ASGI/WSGI 브리지를 검사한다. Docker는 Linux 컨테이너 엔진과 BuildKit을 사용한다.

```sh
docker build --platform linux/amd64 --target verify -t pyrustc-verify:local .
docker build --platform linux/amd64 --target compat-verify -t pyrustc-compat-verify:local .
docker build --platform linux/amd64 --target compat-server-verify -t pyrustc-bridge-verify:local .
```

`scripts/verify-web-container.ps1`은 기본 네이티브 HTTP·SQLite 예제를 빌드한다. 같은 볼륨에 연결한 두 개의 컨테이너에서 BLOB 저장 후 재시작 조회를 검사한다.

```powershell
.\scripts\verify-web-container.ps1
```

## 원본 FastAPI·Django 참조 앱

Windows CPython 3.14 환경에서 고정한 패키지를 설치해 폭넓은 기준 실행을 재현한다. 기록된 TCP 비교의 CPython 버전은 3.14.8이다.

```powershell
py -3.14 scripts/prepare-web-compat.py
& target/web-compat/venv/Scripts/python.exe scripts/web-fastapi-reference.py
& target/web-compat/venv/Scripts/python.exe scripts/web-django-reference.py
py -3.14 scripts/prepare-web-compat.py --inventory
py -3.14 scripts/prepare-web-compat.py --verify
```

위 명령의 `compat/web/manifest.toml`과 `compat/web/compatibility.json`은 CPython 기준 수집 상태를 기록한다. 저장소에 제공하는 Linux V131·V105 네이티브 실행 증거는 [TCP 요약](evidence/native-web.json)에 있다.

정확히 같은 V131·V105 이미지를 처음부터 다시 만들려면 각 실험에서 동결한 빌드 입력이 필요하다. 여기에는 소스 인벤토리와 선별 모듈 목록, 빌드 문맥과 Dockerfile, 런타임 소스 스냅샷이 포함된다. Django 실험에는 읽기 전용 SQLite 기준 파일도 필요하다. 이 체크포인트의 전체 빌드 문맥은 로컬 `target/`에 보관됐다. 저장소의 [패키지 소스 수집 및 검사](../compat/web/package-sources/README.md)는 동결 입력을 만드는 일반 경로를 설명한다.

`scripts/verify-original-web-container.py`는 이미 빌드한 호환 이미지의 TCP 요청과 ELF 의존성을 검사한다. Django는 `--django-database`로 읽기 전용 비교 파일을 받는다. 최종 FastAPI 실험은 이 검사기의 요청에 긴 준비 대기와 원시 응답 캡처를 추가한 로컬 실행을 사용했다. 공개된 [증거 요약](evidence/native-web.json)의 응답 해시는 각 실험에서 수집한 실제 결과다.

## 10종 벤치마크

Windows x86-64와 PowerShell 7을 사용한다. 동일 호스트 비교에는 CPython 3.14·3.15 실행 파일을 등록하고 CPython 3.15의 JIT 활성 가능 여부를 확인한다. 준비 스크립트는 고정한 CPython 3.12, PyPy, RustPython 및 RustPython 표준 라이브러리의 아카이브 해시를 검사한다.

```powershell
.\scripts\setup.ps1
.\scripts\setup-benchmark-runtimes.ps1
py -3.15 scripts/compare-benchmarks.py build
py -3.15 scripts/compare-benchmarks.py measure --memory-repetitions 3 --result shared-results.json
```

개선 전후를 같은 실행에서 비교하려면 개선 전 컴파일러로 생성한 바이너리와 manifest를 보존하고 `measure --baseline-manifest <manifest>`로 지정한다. 기록에 사용한 CPU, 입력과 준비 실행, 통계 집계, 미지원 항목은 [실험 기록](EXPERIMENTS.md)에 있다. `scripts/benchmark.ps1`의 초기 6종 실행은 프로세스 시작 시간을 포함하는 별도 프로토콜이다.

## FastAPI·Django 서버 부하 비교

서버 요청 지연, 처리량, 프로세스 RSS는 Linux Docker에서 별도로 측정한다. 고정 CPython 3.14.8 이미지, 기존 네이티브 이미지와 읽기 전용 SQLite 기준 파일을 사용한다. 준비 단계와 실행 명령은 [서버 벤치마크 가이드](../benchmarks/web/README.md)에 있다.

## 공개 저장소 파일

공개 검토 대상은 소스, 스크립트, 고정 의존성 입력과 제3자 고지, Markdown 문서, `docs/evidence/`의 요약 데이터다. `target/`, `dist/` 및 로컬 실행 경로가 포함된 생성 실험 로그는 Git 제외 규칙에 있다. 과거 개발 기록에 나타나는 `target/` 경로는 해당 실험 장비의 로컬 산출물 위치다.

워크스페이스의 Cargo 메타데이터에는 `MIT`가 선언되어 있다. 프로젝트 자체의 루트 라이선스 본문은 현재 빠져 있다. 공개 저장소에는 권리 표기를 확인한 라이선스 본문을 함께 두는 작업이 남아 있다. 제3자 고지와 Python 의존성 라이선스 파일의 위치는 [네이티브 고지](../../../third-party/native-notices/README.md)와 [패키지 소스 문서](../compat/web/package-sources/README.md)에 있다.

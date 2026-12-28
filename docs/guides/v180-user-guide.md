# pyrustc V180 설치·빌드·배포

V180의 검증된 빌드 환경은 Debian 12 x86-64입니다. 빌드에는 시스템 Python 3.11, glibc 2.36, GCC 12.2.0, GNU ld 2.40이 필요합니다. Native HTTP 프로젝트에는 `opt-19`와 `llc-19`의 Debian LLVM 19.1.7도 필요합니다. 설치본은 Native 컴파일러, LLVM 라이브러리와 선택한 실행 경로에 필요한 사전 빌드 파일을 제공합니다.

## 설치

배포본을 푼 뒤 기본 Native 설치는 `install/native`에서, Hybrid가 포함된 설치는 `install/hybrid`에서 다음 명령을 실행합니다. 공식 설치 버전명은 각각 `v180-r1`과 `v180-r1-hybrid`입니다.

```sh
./install.sh --prefix "$HOME/.local"
export PATH="$HOME/.local/bin:$PATH"
pyrustc --version
```

검사가 끝난 버전이 활성화됩니다. 이전 설치본을 다시 활성화하려면 다음 명령에서 실제 설치 버전을 지정합니다.

```sh
./install.sh --prefix "$HOME/.local" --rollback VERSION
```

## 첫 프로그램

새 디렉터리에 다음 세 파일을 만듭니다.

`helpers.py`

```python
def add_two(value: int) -> int:
    return value + 2
```

`main.py`

```python
from helpers import add_two

print(add_two(40))
```

`pyrustc.toml`

```toml
schema_version = 1

[project]
name = "first-project"
kind = "cli"
entry = "main.py"

[build]
profile = "native"
target = "x86_64-unknown-linux-gnu"
```

```sh
pyrustc check --project pyrustc.toml
pyrustc build --project pyrustc.toml -o dist/program
./dist/program
```

출력은 `42`입니다. 프로젝트의 상대 경로는 설정 파일의 위치를 기준으로 해석합니다. 반복 빌드에서 이전 결과를 재사용하려면 Debian 12의 `strace`를 설치하고 빌드 명령에 `--cache-dir .pyrustc-cache`를 추가합니다.

## 서비스 빌드와 배포

지원 범위에 속하는 FastAPI 프로젝트는 `project.kind = "service"`, `project.entry = "app:app"` 또는 검증된 팩토리의 `"app:create_app"`, `build.profile = "native"`로 지정합니다. 지원 범위는 A7-A와 A7-B에서 검증한 선언·라우터·타입·초기화 구조에 한정합니다. 같은 프로젝트에서 `check`와 `build`를 실행합니다.

```sh
pyrustc check --project pyrustc.toml
pyrustc build --project pyrustc.toml -o dist/service
./dist/service --listen 127.0.0.1:8000
```

지원하는 실행 환경은 Debian 12 x86-64입니다. 배포 서버에는 Native ELF와 대상 시스템 라이브러리가 필요합니다. CPython과 컴파일 도구는 빌드 환경에 둡니다. 실행 후 루프백에서 앱의 정상·오류 요청을 확인합니다. 배포 전에 이전 승인 ELF를 별도로 보존합니다. 서비스 롤백은 이전 ELF를 다시 배포하고 재시작한 뒤 TCP 응답을 확인하는 절차입니다. 영속 데이터는 자체 복구 계약을 따릅니다.

## 프로파일과 오류

Native는 지원되는 Python 및 FastAPI 기능을 독립 ELF로 빌드합니다. 기존 호환 실행이 필요한 CLI 프로젝트는 Hybrid가 포함된 배포본을 설치하고 `build.profile = "hybrid"`를 명시합니다. 원본 콘솔 진입점은 지원 범위에서 `module:function`으로 지정할 수 있습니다. 잠긴 외부 의존성은 빌드 전에 준비하고 `dependencies.lockfile`로 연결합니다.

| 종료 코드 | 확인할 내용 |
| --- | --- |
| 0 | 명령 성공 |
| 1 | 원본 소스 오류 또는 선택 프로파일의 미지원 기능 |
| 2 | 명령 인자 또는 프로젝트 설정 |
| 3 | 빌드 환경, 필수 도구, 링커 또는 내부 컴파일 오류 |

기존 성공 ELF는 실패한 빌드에서 보존됩니다. Native 서비스의 요청 기록은 `PYRUSTC_HTTP_LOG=1`로 활성화합니다. 이 기록의 HTTP 상태는 서버가 준비한 상태이며, 실제 전달 완료는 클라이언트가 응답 전체를 수신했는지 확인해 판정합니다.

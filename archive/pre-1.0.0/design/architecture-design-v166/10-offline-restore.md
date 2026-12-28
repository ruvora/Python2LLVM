# V166 오프라인 복원 검증

V166을 공식 개발 기준선으로 확정했다. Linux x86-64 도구체인 이미지를 새 컨테이너에서 `--network none`으로 실행하고 보존본만 읽기 전용으로 연결했다. 도구체인은 Rust 1.100.1, LLVM 19.1.7, GCC 12.2.0이다. 빈 빌드 디렉터리와 보존본에 포함한 Cargo 캐시로 컴파일러와 V159 브리지를 오프라인 재빌드했다.

| 검증 항목 | 결과 |
| --- | --- |
| 보존본 | `pyrustc-v166-linux-x86_64.tar.gz` |
| 보존본 SHA-256 | `1ab80be434428c4824045be3dc1f1d2c69537c5395fe1c674731ea7dcebbfbf1` |
| 보존본 내부 체크섬 | 17,812개 모두 일치 |
| 깨끗한 컴파일러 빌드 및 단위·MIR 검증 | 빌드 성공, 37건 통과 |
| 문자열 딕셔너리 및 긴 키 ELF | 21종에서 입력 0과 1,000을 실행했다. 보존·재빌드 ELF와 보존 Rust 대조군 3개가 같은 출력을 냈다. |
| 기존 긴 키의 독립 호출 실행기 | 두 입력에서 보존·재빌드 실행기와 각 Rust 대조군의 체크섬 결과가 일치했다. |
| KeyError | 5종에서 키 payload, 최초 오류 줄, 종료 상태, 오류 이전 표준 출력이 일치했다. |
| V159 브리지 | 보존·재빌드 조합에서 실제 입력 73을 받아 각각 73을 반환했다. |

| 바이너리 | 승인 보존본 SHA-256 | 오프라인 재빌드 SHA-256 |
| --- | --- | --- |
| `pyrustc-native` | `2cd9e2c5e263e0181664d1b83d8685cf3e1a75181a6820fe14ed49ffbed8ef5c` | `b4cb6daef6b6e18ea7239243d122bf088ef27a1349dd0e8ca72b3ab7de213c0d` |
| `libpyrustc_native_bridge.a` | `49eaff2d6aac3f686c99bef9ba1bdc7b363f9063f66b9aae3eb5c1bf6dfa4188` | `f7b773a809acf7d1495e1c16994babdc174ee75c2ca4d381c014aa7b72a7aca9` |

깨끗한 재빌드에서는 승인 바이너리와 별도의 체크섬이 나왔다. 성능 회귀 기준선은 승인 보존 ELF를 사용한다. 재빌드 산출물은 같은 소스가 오프라인에서 빌드되고 대표 실행 결과가 일치하는지 확인하는 데 사용했다.

첫 복원 실행에서 검증 스크립트가 TLS용 시스템 로더를 허용하지 않아 순수 문자열 딕셔너리 ELF의 의존성 검사가 중단됐다. 허용 범위에 Linux 시스템 로더를 포함하고 실제 ELF 인터프리터 경로까지 확인하도록 수정했다. 호환 런타임과 V159 브리지 미연결 검사는 별도로 유지했다. 실행 파일과 제품 소스의 내용은 같으며, 첫 시도와 최종 실행의 로그를 각각 보존했다.

## 재현

사전에 로컬에 준비된 도구체인 이미지 ID는 `sha256:f15be38b43bc6447f171509a8112fd50b144519f5e9334f29a48e2fceab1930c`다. 다음 예에서는 `dist`의 보존본과 체크섬을 읽기 전용으로 연결한다.

```sh
docker run --rm --pull never --network none --platform linux/amd64 \
  --mount "type=bind,source=$(pwd)/dist,target=/dist,readonly" \
  --entrypoint /bin/sh \
  sha256:f15be38b43bc6447f171509a8112fd50b144519f5e9334f29a48e2fceab1930c \
  -c 'cd /dist && sha256sum -c pyrustc-v166-linux-x86_64.tar.gz.sha256 &&
      tar -xOzf pyrustc-v166-linux-x86_64.tar.gz pyrustc-v166/verify/restore.sh > /tmp/restore.sh &&
      sh /tmp/restore.sh /dist'
```

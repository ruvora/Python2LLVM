# V168 오프라인 복원 및 공식 기준선

오프라인 복원 및 재빌드를 완료하고 **V168을 공식 Linux x86-64 개발 기준선으로 확정했다.** 기준선은 리뷰에서 승인된 컴파일러 ELF를 가리킨다. [공식 기준선 지정 파일](../../dist/pyrustc-native-baseline.json) · [복원 검증 JSON](../../dist/pyrustc-v168-linux-x86_64.restore.json) · [전체 복원 로그](../../dist/pyrustc-v168-linux-x86_64.restore.log)

| 보존 항목 | 값 |
| --- | --- |
| 보존본 | `pyrustc-v168-linux-x86_64.tar.gz` · 91,886,975B |
| 보존본 SHA-256 | `418304fa8c23fd20a692b8642c34953035f7a3899caea084fc50a1fce9ad1d8c` |
| 승인 컴파일러 SHA-256 | `ee0359849c7c838562a9db54da581998f1069e37eb3ec86e4625ac057e32bba1` |
| 고정 소스 목록 SHA-256 | `8246c45f81bf344d10a7353d44243779a720c2b3efea9f7dd840185403aad11c` |
| 내부 파일 무결성 | 4,203/4,203 일치 |

보존본에는 승인 컴파일러와 소스 122개, 잠긴 의존성 캐시, V159 브리지, 신규 계측 ELF 및 생성 코드, V167 승인 ELF, 원표본과 재심사 스크립트를 넣었다. 압축 워크로드는 기존 승인 **92.70~96.92%**와 신규 독립 측정 **84.39~93.38%**를 각각 보존했다. 기존 승인과 바이트가 동일한 ELF의 검증 결과를 최종 집계에 사용했다. [최종 승인 기록](06-release-record.md)

첫 복원에서 Cargo가 독립 실행형 Rust 대조군 소스를 통합 테스트로 선택했다. 승인 시 사용한 라이브러리 테스트 범위인 `cargo test --lib`를 복원 스크립트에 명시하고 그 범위에서 다시 검증했다. 두 시도의 승인 컴파일러와 제품 소스는 동일하다. [첫 복원 기록](../../target/native-v168/final-stabilization/restore-attempt-1/pyrustc-v168-linux-x86_64.restore.log)

| 오프라인 검증 | 결과 |
| --- | --- |
| 컴파일러 및 V159 브리지 | `--offline --locked` 재빌드 성공, 컴파일러 단위·MIR 49/49, 브리지 단위 3/3 |
| 신규 계측 ELF | 15/15 보존본·재생성본·두 Rust 대조군 실행 결과 일치 |
| V167 승인 ELF | 90/90 보존본·재생성본 실행 결과 일치, 긴 키 독립 호출 실행기 추가 일치 |
| 압축 증거 | 기존 승인 ELF와 바이트 동일한 재생성본의 증거 유지, 새 미확정 표본 보존, 복원 실행 결과 일치 |
| 의미론·메모리 안전성 | 보존된 CPython 3.14.8 오라클 기준 80회 및 진단 3건, 저장소 구성 3종 sanitizer 통과 |
| V159 C ABI | 양쪽 아카이브 ABI 버전 1, 보존·재빌드 컴파일러와 라이브러리 네 조합의 i64 왕복 16/16 |
| 재심사 증거 | 원본 JSON 40개와 대표 ELF 9개 해시 검증, 저장 표본으로 정량 판정 집계 재계산 |

| 바이너리 | 승인 보존본 SHA-256 | 오프라인 재빌드 SHA-256 |
| --- | --- | --- |
| `pyrustc-native` | `ee0359849c7c838562a9db54da581998f1069e37eb3ec86e4625ac057e32bba1` | `280396b0bc98b9bdc36e2eab14f824d911f6fa54a1c4bacc22bcd9bbb60cf501` |
| `libpyrustc_native_bridge.a` | `49eaff2d6aac3f686c99bef9ba1bdc7b363f9063f66b9aae3eb5c1bf6dfa4188` | `958e21ec9dfa1843f42d36b95e8fb27e4b00efa087fe436544a8ba4503c15bfa` |

복원 실행에서 신규 2개와 회귀 3개 ELF가 보존본과 바이트 단위로도 일치했다. 전체 재생성본에는 실행 결과 동등성을 적용했다. 정량 릴리스는 승인 후보의 원표본과 동일 ELF에 연결된 기존 승인 근거를 사용한다. [보존본](../../dist/pyrustc-v168-linux-x86_64.tar.gz) · [보존본 SHA-256 파일](../../dist/pyrustc-v168-linux-x86_64.tar.gz.sha256)

## 재현 방법

로컬 Linux x86-64 도구체인 이미지에 Rust 1.100.1, LLVM 19.1.7, GCC 12.2.0이 준비돼 있어야 한다. 아래 실행은 `/dist`만 읽기 전용으로 연결하고, 새 컨테이너의 네트워크를 차단한다. 복원 스크립트는 빈 빌드 디렉터리와 아카이브에 포함된 Cargo 캐시를 사용한다. [격리 구성](../../dist/pyrustc-v168-linux-x86_64.isolation.json)

```sh
docker run --rm --pull never --network none --platform linux/amd64 \
  --env CARGO_BUILD_JOBS=4 \
  --mount "type=bind,source=$(pwd)/dist,target=/dist,readonly" \
  --entrypoint /bin/sh \
  sha256:f15be38b43bc6447f171509a8112fd50b144519f5e9334f29a48e2fceab1930c \
  -c 'cd /dist && sha256sum -c pyrustc-v168-linux-x86_64.tar.gz.sha256 &&
      tar -xOzf pyrustc-v168-linux-x86_64.tar.gz pyrustc-v168/verify/restore.sh > /tmp/restore-v168.sh &&
      sh /tmp/restore-v168.sh /dist'
```

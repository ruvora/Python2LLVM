# V167 오프라인 복원 및 공식 기준선

V167을 공식 Linux x86-64 개발 기준선으로 확정했다. 보존본에는 승인 컴파일러, V159 브리지, 고정한 소스와 Cargo 캐시, ELF·생성 IR·어셈블리, 정량 및 안전성 원자료를 포함했다. 기준선에는 최종 승인 및 계측에 사용한 컴파일러 ELF를 지정했다. [기준선 지정 파일](../../dist/pyrustc-native-baseline.json) · [릴리스 승인 기록](09-release-record.md)

| 항목 | 결과 |
| --- | --- |
| 보존본 | `pyrustc-v167-linux-x86_64.tar.gz`, 141,437,435B |
| 보존본 SHA-256 | `97a19ff955fdaf05dc78a62ae1bb3cae32a93df00fb79df505470a357f0514d6` |
| 내부 파일 체크섬 | 8,558/8,558 일치 |
| 오프라인 재빌드 | 컴파일러와 V159 브리지 성공, 단위·MIR 43/43 |
| 참조 리스트 저장소 | ASan·UBSan·LeakSanitizer 통과 |
| V167 계측 항목 | 19/19. 보존·재빌드 ELF 및 승인 Rust 대조군이 입력 0과 1,000에서 동일한 출력 |
| V166 회귀 ELF | 71/71. 보존·재빌드 ELF가 입력 0과 8에서 동일한 출력, 독립 호출 실행기도 입력 0과 1,000에서 일치 |
| 참조 리스트 의미론 | 23/23. 입력 오류 4건의 최초 오류, 진단 위치 및 표준 출력 포함 |
| V159 브리지 | 승인 및 재빌드 컴파일러·브리지 조합이 입력 73을 각각 73으로 반환 |

| 바이너리 | 승인 보존본 SHA-256 | 오프라인 재빌드 SHA-256 |
| --- | --- | --- |
| `pyrustc-native` | `e4d26a259b5a507a17872f493d32763c9f543a352fe19b64cc165088996784c6` | `fa87d0a320d44e9b3f384f8e04ad29c7ce7b7b40a87d11381304dd65e3e1469e` |
| `libpyrustc_native_bridge.a` | `49eaff2d6aac3f686c99bef9ba1bdc7b363f9063f66b9aae3eb5c1bf6dfa4188` | `1e350957673e8ee3901e169503f3345f26528b02788b8d8666997f9013c63cf1` |

복원 산출물은 별도 SHA-256과 실행 동등성 결과로 기록했다. 복원 실험에서 새로 생성한 ELF 중 V167 2개와 V166 회귀 1개가 보존본과 바이트 단위로 일치했다. 정량 승인 당시의 후보·계측 ELF 체크섬 검증은 V167 계측 항목 19/19와 V166 승인 ELF 71/71이다. [정량 비교와 후보 체크섬 근거](08-release-stabilization.md)

패키징 점검에서 V166 상위 체크섬 전사와 디렉터리 항목 처리를 교정했다. V166의 문자열 길이 두 배 증가 사례를 포함한 복원용 입력은 0과 8로 제한했다. 승인 성능 측정에 사용한 원본 입력과 CPU·RSS 표본은 각기 보존했다.

[보존본](../../dist/pyrustc-v167-linux-x86_64.tar.gz) · [SHA-256](../../dist/pyrustc-v167-linux-x86_64.tar.gz.sha256) · [복원 로그](../../dist/pyrustc-v167-linux-x86_64.restore.log) · [검증 JSON](../../dist/pyrustc-v167-linux-x86_64.restore.json) · [격리 구성](../../dist/pyrustc-v167-linux-x86_64.isolation.json)

## 재현 방법

로컬에 준비된 Linux x86-64 도구체인 이미지 `sha256:f15be38b43bc6447f171509a8112fd50b144519f5e9334f29a48e2fceab1930c`를 사용한다. Rust 1.100.1, LLVM 19.1.7, GCC 12.2.0 환경이다. 새 컨테이너에서 읽기 전용 `/dist`만 연결하고, 빈 Cargo 빌드 디렉터리와 아카이브의 Cargo 캐시를 사용한다.

```sh
docker run --rm --pull never --network none --platform linux/amd64 \
  --env CARGO_BUILD_JOBS=4 \
  --mount "type=bind,source=$(pwd)/dist,target=/dist,readonly" \
  --entrypoint /bin/sh \
  sha256:f15be38b43bc6447f171509a8112fd50b144519f5e9334f29a48e2fceab1930c \
  -c 'cd /dist && sha256sum -c pyrustc-v167-linux-x86_64.tar.gz.sha256 &&
      tar -xOzf pyrustc-v167-linux-x86_64.tar.gz pyrustc-v167/verify/restore.sh > /tmp/restore.sh &&
      sh /tmp/restore.sh /dist'
```

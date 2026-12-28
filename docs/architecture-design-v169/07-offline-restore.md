# V169 r15 공식 릴리스 보존 및 오프라인 복원

R169-F01~03의 보존·복원 검증을 완료하고 **V169를 공식 Linux x86-64 개발 기준선으로 확정했다.** 기준선이 가리키는 바이너리는 재심사에서 승인된 r15다. [공식 기준선 지정 파일](../../dist/pyrustc-native-baseline.json) · [오프라인 복원 JSON](../../dist/pyrustc-v169-linux-x86_64.restore.json) · [전체 복원 로그](../../dist/pyrustc-v169-linux-x86_64.restore.log)

V169 r15는 Linux x86-64용 `list[Record]`를 지원한다. 리스트의 24B 디스크립터와 8B 레코드 참조 슬롯은 가변 레코드의 동일성을 유지한다. `pop`은 기존 소유권을 반환 값으로 이전하고, 슬라이스는 슬롯 배열을 독립적으로 유지하면서 같은 레코드를 참조한다. 최종 r15는 독립 소유자의 생존이 VerifiedMir에서 증명된 경로에서 마지막 해제 분기를 생략한다. [구현 및 정량 검증](06-pop-release-and-relative-resolution.md)

## 승인 후보와 보존본

| 항목 | 값 |
| --- | --- |
| 공식 릴리스 식별자 | V169 r15 |
| 컴파일러 내부 버전 | `0.167.0` |
| 승인 컴파일러 SHA-256 | `aaacd36e29ca919b55647909ce2412ad73999475dfd48cdff14158a710b5f65d` |
| 배포 보존본 | `dist/pyrustc-v169-linux-x86_64.tar.gz` |
| 크기 | 385,293,794바이트 |
| 배포 보존본 SHA-256 | `48f45d5eac8c7b5ca2b40c6e6e32e1efbd84fe7edc8d0ad8a1f7936892b59a4c` |
| 고정 소스 매니페스트 SHA-256 | `4d66675434068f7bf19a2c7ea9071cf2932150f1a84381c72b41e25c1275ac42` |

보존본의 최상위 `RELEASE-BASELINE.json`은 승인 컴파일러, V159 브리지, 신규 16종의 계측 ELF 및 두 Rust 대조군, V168 승인 ELF 107종과 생성 산출물의 위치와 해시를 기록한다. `evidence/pyrustc-v169-r15-resolution-review.zip`에는 신규 HIR·MIR·LLVM IR·어셈블리, 실행별 원표본, 개별 판정 JSON, 재계산 검증기 및 안전성 기록이 들어 있다. 이 ZIP에 r12 확인과 그 이전 안정화·전체 검증 증거가 연결돼 있다. 초기 구현 검토 ZIP도 별도로 포함했다. [배포 보존본](../../dist/pyrustc-v169-linux-x86_64.tar.gz) · [SHA-256](../../dist/pyrustc-v169-linux-x86_64.tar.gz.sha256)

## 승인된 정량 결과

| 게이트 | 통과 | 최종 결과 |
| --- | ---: | --- |
| 실용 Rust 신규 CPU | 16/16 | 효율 하한 최저 94.35% |
| 동일 C 저장소 Rust 신규 CPU | 16/16 | 효율 하한 최저 90.71% |
| 신규 최대 RSS | 32/32 | 비율 상한 최대 99.60% |
| V168 상대 CPU | 99/99 | 105% 이내 |
| V168 상대 RSS | 100/100 | 110% 이내 |
| V168 승인 ELF 바이트 일치 | 107/107 | 실제 V168 공식 보존본과 대조 |

마지막 `pop`의 실용 Rust 대비 95% 신뢰구간은 94.99~96.28%다. 이전 미달과 미확정 표본은 각각 원래 프로토콜과 함께 보존했다. V168 압축 워크로드는 기존 승인 92.70~96.92% 및 새 독립 측정 미확정 84.39~93.38%를 별도로 기록한다. 정량 기준은 승인 ELF와 연결된 원표본을 사용한다.

## 오프라인 복원 결과

| 항목 | 직접 검증 결과 |
| --- | --- |
| 외부 보존본 및 내부 매니페스트 | 배포 SHA-256 일치, 내부 파일 2,685/2,685 검증 |
| 재심사 증거 | 내부 파일 778/778 검증, 저장 원표본에서 정량 판정 재계산 일치 |
| 잠긴 의존성의 오프라인 재빌드 | 컴파일러 및 V159 브리지 성공 |
| 단위 테스트 | 컴파일러 단위·MIR 57/57, 브리지 3/3 통과 |
| V169 신규 실행 | 16/16의 보존본·재생성본·두 Rust 대조군 출력 일치, 각 입력 0 및 64 |
| V168 기존 실행 | 기존 107/107 ELF 해시 검증, 대표 7/7의 보존본·재생성본 출력 일치 |
| V159 ABI | 두 브리지의 ABI 버전 1 확인, 보존·재빌드 조합 네 가지의 i64 왕복 16/16 |
| 의미론과 메모리 안전성 | CPython 차등·sanitizer 96회 및 컴파일 진단 1건, ASan·UBSan·LeakSanitizer 저장소 실패 주입 통과 |

대표 V168 실행에는 승인·신규 압축 ELF, 공유 값 보존, 교차 뷰, 정수 딕셔너리 무작위 조회, 스칼라 레코드 갱신과 Latin-1 문자열 연결을 포함했다. 신구 바이너리의 SHA-256을 각각 기록했다. 복원 실행의 출력과 ABI는 일치했으며, 아래 재빌드 산출물의 해시는 승인 보존본과 다르다. 성능 판정에는 보존된 승인 산출물의 증거를 적용했다. [복원 검증 JSON](../../dist/pyrustc-v169-linux-x86_64.restore.json) · [컨테이너 격리 기록](../../dist/pyrustc-v169-linux-x86_64.isolation.json)

| 바이너리 | 승인 보존본 SHA-256 | 오프라인 재빌드 SHA-256 |
| --- | --- | --- |
| 컴파일러 | `aaacd36e29ca919b55647909ce2412ad73999475dfd48cdff14158a710b5f65d` | `6db47dcbfe6684a980b266b539dbef2774d3e814cf2340370b5c9871d963b9c5` |
| V159 브리지 | `49eaff2d6aac3f686c99bef9ba1bdc7b363f9063f66b9aae3eb5c1bf6dfa4188` | `11c004aac49533b1cfc1cf2f90f832416607522352fe2bc0e6d117327fba26d7` |

## 복원 재현

V168에 사용한 Linux x86-64 이미지에서 Rust 1.100.1, LLVM 19.1.7, GCC 12.2.0 도구체인을 사용한다. 네트워크를 차단하고 배포 폴더를 읽기 전용으로 연결한다. 보존본의 Cargo 캐시를 빈 작업 디렉터리에 풀고 의존성 잠금 파일을 적용해 컴파일러와 브리지를 재빌드한다.

```sh
docker run --rm --pull never --network none --platform linux/amd64 \
  --env CARGO_BUILD_JOBS=4 \
  --mount "type=bind,source=$(pwd)/dist,target=/dist,readonly" \
  --entrypoint /bin/sh \
  sha256:f15be38b43bc6447f171509a8112fd50b144519f5e9334f29a48e2fceab1930c \
  -c 'cd /dist && sha256sum -c pyrustc-v169-linux-x86_64.tar.gz.sha256 &&
      tar -xOzf pyrustc-v169-linux-x86_64.tar.gz pyrustc-v169/verify/restore.sh > /tmp/restore-v169.sh &&
      sh /tmp/restore-v169.sh /dist'
```
